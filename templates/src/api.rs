use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::StatusCode,
    routing::{delete, get, post, put},
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock, Mutex};

pub static SPEC: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(super::SPEC).unwrap());
#[derive(Clone)]
pub struct Identity {
    pub role: String,
    pub tenant: String,
    pub user: String,
}
impl Identity {
    pub fn allows(&self, op: &str) -> bool {
        !self.tenant.is_empty()
            && !self.user.is_empty()
            && SPEC["roles"][&self.role]["allow"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == op))
    }
    pub fn owner(&self) -> Option<&str> {
        (SPEC["roles"][&self.role]["scope"] != "tenant").then_some(self.user.as_str())
    }
}
#[derive(Clone)]
pub struct App {
    pub db: Arc<Mutex<Connection>>,
    pub identity: Option<Identity>,
}
pub type Error = (StatusCode, Json<Value>);
pub type Response = Result<Json<Value>, Error>;
pub fn error(status: StatusCode) -> Error {
    (status, Json(json!({"error":status.as_u16()})))
}
impl App {
    pub fn runtime(&self, op: &str) -> Result<&Identity, Error> {
        let id = self.authorize(op)?;
        if !SPEC["runtime_mcp"]["allow"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == op)
        {
            return Err(error(StatusCode::FORBIDDEN));
        }
        Ok(id)
    }
    pub fn authorize(&self, op: &str) -> Result<&Identity, Error> {
        self.identity
            .as_ref()
            .filter(|id| id.allows(op))
            .ok_or_else(|| error(StatusCode::FORBIDDEN))
    }
}
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub page: Option<u32>,
    pub q: Option<String>,
    pub id: Option<String>,
}
#[derive(Serialize)]
struct Order {
    id: String,
    amount: i64,
    status: String,
    created_at: String,
    currency: String,
}
pub fn list_orders(app: &App, f: Filter) -> Response {
    let id = app.authorize("orders.list")?;
    let page = f.page.unwrap_or(1);
    if page == 0 {
        return Err(error(StatusCode::BAD_REQUEST));
    }
    let internal = |_| error(StatusCode::INTERNAL_SERVER_ERROR);
    let db = app
        .db
        .lock()
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR))?;
    let filter = "FROM orders WHERE tenant_id=?1 AND (?2 IS NULL OR owner_id=?2) AND (instr(id,?3)>0 OR instr(status,?3)>0) AND (?4 IS NULL OR id=?4)";
    let q = f.q.unwrap_or_default();
    let total: i64 = db
        .query_row(
            &format!("SELECT count(*) {filter}"),
            params![id.tenant, id.owner(), q, f.id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    let mut query=db.prepare(&format!("SELECT id,amount,status,created_at,currency {filter} ORDER BY created_at DESC,id LIMIT 21 OFFSET ?5")).map_err(internal)?;
    let mut rows = query
        .query_map(
            params![id.tenant, id.owner(), q, f.id, i64::from(page - 1) * 20],
            |r| {
                Ok(Order {
                    id: r.get(0)?,
                    amount: r.get(1)?,
                    status: r.get(2)?,
                    created_at: r.get(3)?,
                    currency: r.get(4)?,
                })
            },
        )
        .map_err(internal)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(internal)?;
    let more = rows.len() > 20;
    rows.truncate(20);
    Ok(Json(json!({"orders":rows,"more":more,"total":total})))
}
async fn list(State(app): State<App>, q: Result<Query<Filter>, QueryRejection>) -> Response {
    list_orders(&app, q.map_err(|_| error(StatusCode::BAD_REQUEST))?.0)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Amount {
    amount: i64,
}
fn write(
    app: App,
    op: &str,
    key: String,
    input: Option<Result<Json<Amount>, JsonRejection>>,
) -> Response {
    let id = app.authorize(op)?;
    let bad = || error(StatusCode::BAD_REQUEST);
    let amount = match input {
        Some(Ok(Json(a))) if (1..=9007199254740991).contains(&a.amount) => a.amount,
        None => 0,
        _ => return Err(bad()),
    };
    let db = app
        .db
        .lock()
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR))?;
    let n=match op{
 "orders.create"=>db.execute("INSERT INTO orders(id,tenant_id,owner_id,amount,status,created_at) VALUES(?,?,?,?,'pending',strftime('%Y-%m-%dT%H:%M:%SZ','now'))",params![key,id.tenant,id.user,amount]),
 "orders.update"=>db.execute("UPDATE orders SET amount=?4 WHERE id=?1 AND tenant_id=?2 AND (?3 IS NULL OR owner_id=?3) AND status='pending'",params![key,id.tenant,id.owner(),amount]),
 "orders.delete"=>db.execute("DELETE FROM orders WHERE id=?1 AND tenant_id=?2 AND (?3 IS NULL OR owner_id=?3) AND status='pending'",params![key,id.tenant,id.owner()]),
 _=>return Err(error(StatusCode::FORBIDDEN))
 }.map_err(|_|bad())?;
    if n != 1 {
        return Err(error(StatusCode::NOT_FOUND));
    }
    Ok(Json(json!({"id":key})))
}
pub fn router(app: App) -> Router {
    let mut router = Router::new().route(
        "/permissions",
        get(|State(app): State<App>| async move {
            let id = app.authorize("orders.list")?;
            Ok::<_, Error>(Json(SPEC["roles"][&id.role]["allow"].clone()))
        }),
    );
    let enabled = |op: &str| {
        SPEC["roles"]
            .as_object()
            .unwrap()
            .values()
            .any(|r| r["allow"].as_array().unwrap().iter().any(|v| v == op))
    };
    if enabled("revenue.export") {
        router = router.route("/revenue/{format}", get(super::export::download));
    }
    if enabled("revenue.read") {
        router = router.route("/revenue", get(super::revenue::get));
    }
    if enabled("checkout.simulate") {
        router = router.route(
            "/simulate",
            post(|State(a): State<App>, Json(e)| async move { super::payment::simulate(&a, e) }),
        );
    }
    if enabled("checkout.refund_mock") {
        router = router
            .route(
                "/refund",
                post(|State(a): State<App>, Json(e)| async move { super::payment::refund(&a, e) }),
            )
            .route("/refund/{key}", get(super::payment::refund_status));
    }
    if enabled("orders.list") {
        router = router.route("/orders", get(list));
    }
    if enabled("orders.create") {
        router = router.route(
            "/orders/{id}",
            post(|State(a), Path(k), body| async move { write(a, "orders.create", k, Some(body)) }),
        );
    }
    if enabled("orders.update") {
        router = router.route(
            "/orders/{id}",
            put(|State(a), Path(k), body| async move { write(a, "orders.update", k, Some(body)) }),
        );
    }
    if enabled("orders.delete") {
        router = router.route(
            "/orders/{id}",
            delete(|State(a), Path(k)| async move { write(a, "orders.delete", k, None) }),
        );
    }
    router
        .fallback(|| async { error(StatusCode::NOT_FOUND) })
        .method_not_allowed_fallback(|| async { error(StatusCode::METHOD_NOT_ALLOWED) })
        .with_state(app)
}
