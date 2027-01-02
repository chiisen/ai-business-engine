use crate::rules;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use rusqlite::{
    Connection, OptionalExtension, params_from_iter,
    types::{Value as SqlValue, ValueRef},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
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
        SPEC["roles"][&self.role]["allow"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == op))
    }

    pub fn owner(&self) -> Option<&str> {
        (SPEC["roles"][&self.role]["scope"] == "owned").then_some(self.user.as_str())
    }
}

#[derive(Clone)]
pub struct App {
    pub db: Arc<Mutex<Connection>>,
    pub identity: Option<Identity>,
}

pub type Error = (StatusCode, Json<Value>);
pub type Response = Result<Json<Value>, Error>;

pub fn error(status: StatusCode, msg: &str) -> Error {
    (status, Json(json!({ "error": msg })))
}

impl App {
    pub fn authorize(&self, op: &str) -> Result<&Identity, Error> {
        let id = self
            .identity
            .as_ref()
            .filter(|id| id.allows(op))
            .ok_or_else(|| error(StatusCode::FORBIDDEN, "forbidden"))?;
        Ok(id)
    }

    pub fn permissions(&self) -> Vec<String> {
        let Some(id) = &self.identity else {
            return vec![];
        };
        SPEC["roles"][&id.role]["allow"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn find_entity(name: &str) -> Option<&'static Value> {
    SPEC["entities"]
        .as_array()?
        .iter()
        .find(|e| e["id"].as_str() == Some(name))
}

fn is_required(entity: &Value, field: &str) -> bool {
    if matches!(field, "id" | "tenant_id" | "owner_id") {
        return true;
    }
    match entity.get("required").and_then(Value::as_array) {
        Some(list) => list.iter().any(|v| v.as_str() == Some(field)),
        None => true,
    }
}

fn is_uuid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !matches!(b, b'0'..=b'9' | b'a'..=b'f') {
            return false;
        }
    }
    true
}

fn to_sql(field: &str, ty: &str, required: bool, raw: Option<&Value>) -> Result<SqlValue, Error> {
    let Some(val) = raw else {
        if required {
            return Err(error(StatusCode::BAD_REQUEST, "missing required field"));
        }
        return Ok(SqlValue::Null);
    };
    if val.is_null() {
        if required {
            return Err(error(StatusCode::BAD_REQUEST, "missing required field"));
        }
        return Ok(SqlValue::Null);
    }
    match ty {
        "uuid" => {
            let s = val
                .as_str()
                .filter(|s| is_uuid(s))
                .ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid uuid"))?;
            Ok(SqlValue::Text(s.to_owned()))
        }
        "string" | "datetime" | "order_status" => {
            let s = val
                .as_str()
                .ok_or_else(|| error(StatusCode::BAD_REQUEST, "expected string"))?;
            if required && s.is_empty() {
                return Err(error(StatusCode::BAD_REQUEST, "empty required field"));
            }
            if ty == "datetime" && s.len() != 20 {
                return Err(error(StatusCode::BAD_REQUEST, "invalid datetime"));
            }
            Ok(SqlValue::Text(s.to_owned()))
        }
        "money" => {
            let n = val
                .as_i64()
                .filter(|&n| n >= 0)
                .ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid money"))?;
            Ok(SqlValue::Integer(n))
        }
        "integer" => {
            let n = val
                .as_i64()
                .ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid integer"))?;
            Ok(SqlValue::Integer(n))
        }
        "boolean" => {
            let b = val
                .as_bool()
                .ok_or_else(|| error(StatusCode::BAD_REQUEST, "invalid boolean"))?;
            Ok(SqlValue::Integer(i64::from(b)))
        }
        _ => Err(error(
            StatusCode::BAD_REQUEST,
            &format!("unsupported field type for {field}"),
        )),
    }
}

fn rule_error(entity: &Value, rule: &str) -> Error {
    let index = SPEC["entities"]
        .as_array()
        .unwrap()
        .iter()
        .position(|item| item["id"] == entity["id"])
        .unwrap();
    error(
        StatusCode::BAD_REQUEST,
        &format!("/entities/{index}/{rule}: invalid value"),
    )
}

fn is_masked_email(value: &str) -> bool {
    if value == "***" {
        return true;
    }
    match value.split_once('@') {
        Some((local, domain)) => {
            let mut chars = local.chars();
            chars.next().is_some() && chars.as_str() == "***" && !domain.is_empty()
        }
        None => false,
    }
}

fn write_error(entity: &Value, err: rusqlite::Error) -> Error {
    // 不透露其他租戶是否持有目標紀錄。
    if err
        .sqlite_error()
        .is_some_and(|e| e.extended_code.get() == 787)
        && entity.get("references").is_some()
    {
        return rule_error(entity, "references");
    }
    map_db_err(err)
}

pub(crate) fn map_db_err(err: rusqlite::Error) -> Error {
    if let rusqlite::Error::SqliteFailure(code, message) = &err
        && code.extended_code.get() == 1811
    {
        return match message.as_deref() {
            Some("slot conflict" | "insufficient stock") => {
                error(StatusCode::CONFLICT, "operation conflict")
            }
            _ => error(StatusCode::BAD_REQUEST, "invalid operation"),
        };
    }
    if let rusqlite::Error::SqliteFailure(f, _) = err {
        match f.extended_code.get() {
            1555 | 2067 => return error(StatusCode::CONFLICT, "unique constraint violation"),
            275 | 787 | 1299 => {
                return error(StatusCode::BAD_REQUEST, "constraint check failed");
            }
            _ => {}
        }
    }
    error(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

fn read_cell(row: &rusqlite::Row<'_>, idx: usize, ty: &str) -> rusqlite::Result<Value> {
    Ok(match row.get_ref(idx)? {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) if ty == "boolean" => json!(n != 0),
        ValueRef::Integer(n) => json!(n),
        ValueRef::Real(n) => json!(n),
        ValueRef::Text(bytes) => json!(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(_) => Value::Null,
    })
}

#[derive(Default, Deserialize)]
pub struct Filter {
    pub page: Option<u32>,
    pub q: Option<String>,
}

pub fn list_records(app: &App, entity_name: &str, filter: Filter) -> Response {
    let entity =
        find_entity(entity_name).ok_or_else(|| error(StatusCode::NOT_FOUND, "unknown entity"))?;
    let id = app.authorize(&format!("{entity_name}.list"))?;
    let employee =
        rules::binding("staff_directory", "employees").filter(|b| b.table == entity_name);
    let department =
        rules::binding("staff_directory", "departments").is_some_and(|b| b.table == entity_name);
    let personal = employee.filter(|_| id.role == "employee");
    let contacts = rules::binding("contact_privacy", "customers")
        .filter(|b| b.table == entity_name && id.owner().is_some());
    let masked = contacts.map(|b| b.field("email"));
    let db = app
        .db
        .lock()
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "lock failed"))?;
    let fields: Vec<(&str, &str)> = entity["fields"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str().unwrap()))
        .filter(|(key, _)| {
            !personal.is_some_and(|b| [b.field("title"), b.field("left_at")].contains(key))
                && !contacts.is_some_and(|b| *key == b.field("phone"))
        })
        .collect();
    let cols = fields
        .iter()
        .map(|(k, _)| {
            if masked == Some(*k) {
                format!(r#"CASE WHEN instr("{k}",'@')>1 THEN substr("{k}",1,1)||'***'||substr("{k}",instr("{k}",'@')) ELSE '***' END"#)
            } else {
                format!("\"{k}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    let page = filter.page.unwrap_or(1).max(1) as i64;
    let offset = (page - 1) * 20;
    let query = filter.q.unwrap_or_default();

    let mut clauses = vec!["\"tenant_id\" = ?1".to_string()];
    let mut params = vec![SqlValue::Text(id.tenant.clone())];
    // 人事主體由在職名冊核對。建立紀錄的 HR 並非該紀錄所指的員工。
    if (employee.is_some() || department) && id.role != "hr" {
        let department = rules::department(&db, id)?;
        match (id.role.as_str(), employee) {
            ("manager", None) => {
                params.push(SqlValue::Text(department));
                clauses.push("id=?2".into());
            }
            ("manager", Some(b)) => {
                params.push(SqlValue::Text(department));
                clauses.push(format!(
                    r#""{}"=?2 AND "{}"='active'"#,
                    b.field("department_id"),
                    b.field("status")
                ));
            }
            ("employee", Some(b)) => {
                params.push(SqlValue::Text(id.user.clone()));
                clauses.push(format!(r#"id=?2 AND "{}"='active'"#, b.field("status")));
            }
            _ => return Err(error(StatusCode::FORBIDDEN, "forbidden")),
        }
    } else if let Some(owner) = id.owner() {
        params.push(SqlValue::Text(owner.to_owned()));
        clauses.push(format!("\"owner_id\" = ?{}", params.len()));
    }
    if !query.is_empty() {
        params.push(SqlValue::Text(format!("%{query}%")));
        let p = params.len();
        let searchable: Vec<String> = fields
            .iter()
            // 敏感欄位也不能透過搜尋命中數被反推。
            .filter(|(k, _)| masked != Some(*k))
            .filter(|(_, ty)| matches!(*ty, "string" | "uuid" | "order_status"))
            .map(|(k, _)| format!("\"{k}\" LIKE ?{p}"))
            .collect();
        if !searchable.is_empty() {
            clauses.push(format!("({})", searchable.join(" OR ")));
        }
    }
    let where_sql = clauses.join(" AND ");
    let total: i64 = db
        .query_row(
            &format!("SELECT count(*) FROM \"{entity_name}\" WHERE {where_sql}"),
            params_from_iter(params.iter()),
            |r| r.get(0),
        )
        .map_err(map_db_err)?;

    let mut page_params = params;
    page_params.push(SqlValue::Integer(21));
    let limit_idx = page_params.len();
    page_params.push(SqlValue::Integer(offset));
    let offset_idx = page_params.len();
    let mut stmt = db
        .prepare(&format!(
            "SELECT {cols} FROM \"{entity_name}\" WHERE {where_sql} ORDER BY \"id\" LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
        ))
        .map_err(map_db_err)?;
    let mut rows = stmt
        .query_map(params_from_iter(page_params.iter()), |row| {
            let mut obj = Map::new();
            for (i, (k, ty)) in fields.iter().enumerate() {
                obj.insert((*k).to_owned(), read_cell(row, i, ty)?);
            }
            Ok(Value::Object(obj))
        })
        .map_err(map_db_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_db_err)?;
    let more = rows.len() > 20;
    rows.truncate(20);
    Ok(Json(json!({ "items": rows, "more": more, "total": total })))
}

pub fn create_record(app: &App, entity_name: &str, payload: Value) -> Response {
    let entity =
        find_entity(entity_name).ok_or_else(|| error(StatusCode::NOT_FOUND, "unknown entity"))?;
    let id = app.authorize(&format!("{entity_name}.create"))?;
    let obj = payload
        .as_object()
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "expected object"))?;
    let fields = entity["fields"].as_object().unwrap();
    let record_id = obj
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| is_uuid(s))
        .map(str::to_owned)
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "valid uuid id required"))?;

    let state = &entity["state"];
    if let Some(field) = state["field"].as_str() {
        if obj
            .get(field)
            .is_some_and(|value| value != &state["initial"])
        {
            return Err(rule_error(entity, "state/initial"));
        }
    }
    let mut cols = Vec::new();
    let mut vals = Vec::new();
    for (k, ty_val) in fields {
        let ty = ty_val.as_str().unwrap();
        let sql_val = match k.as_str() {
            "id" => SqlValue::Text(record_id.clone()),
            "tenant_id" => SqlValue::Text(id.tenant.clone()),
            "owner_id" => SqlValue::Text(id.user.clone()),
            _ if state["field"] == k.as_str() => to_sql(k, ty, true, Some(&state["initial"]))?,
            _ => to_sql(k, ty, is_required(entity, k), obj.get(k))?,
        };
        cols.push(format!("\"{k}\""));
        vals.push(sql_val);
    }
    let placeholders = (1..=vals.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let db = app
        .db
        .lock()
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "lock failed"))?;
    db.execute(
        &format!(
            "INSERT INTO \"{entity_name}\" ({}) VALUES ({placeholders})",
            cols.join(",")
        ),
        params_from_iter(vals.iter()),
    )
    .map_err(|err| write_error(entity, err))?;
    Ok(Json(json!({ "id": record_id })))
}

pub fn update_record(app: &App, entity_name: &str, record_id: &str, payload: Value) -> Response {
    let entity =
        find_entity(entity_name).ok_or_else(|| error(StatusCode::NOT_FOUND, "unknown entity"))?;
    let id = app.authorize(&format!("{entity_name}.update"))?;
    if ["stock_movements", "sales_posting"]
        .into_iter()
        .filter_map(|kind| rules::binding(kind, "products"))
        .any(|b| b.table == entity_name && payload.get(b.field("stock")).is_some())
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "stock changes require a movement",
        ));
    }
    if !is_uuid(record_id) {
        return Err(error(StatusCode::BAD_REQUEST, "invalid uuid"));
    }
    let obj = payload
        .as_object()
        .ok_or_else(|| error(StatusCode::BAD_REQUEST, "expected object"))?;
    // 遮罩後的 email 不可寫回，避免覆蓋真實聯絡資料；錯誤訊息不得包含原 email。
    if rules::binding("contact_privacy", "customers")
        .filter(|b| b.table == entity_name)
        .and_then(|b| obj.get(b.field("email")))
        .and_then(Value::as_str)
        .is_some_and(is_masked_email)
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "masked email cannot be saved",
        ));
    }
    let fields = entity["fields"].as_object().unwrap();
    let mut sets = Vec::new();
    let mut vals = Vec::new();
    for (k, ty_val) in fields {
        if matches!(k.as_str(), "id" | "tenant_id" | "owner_id") {
            continue;
        }
        if let Some(raw) = obj.get(k) {
            let ty = ty_val.as_str().unwrap();
            vals.push(to_sql(k, ty, is_required(entity, k), Some(raw))?);
            sets.push(format!("\"{k}\" = ?{}", vals.len()));
        }
    }
    if sets.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "no updatable fields"));
    }
    vals.push(SqlValue::Text(record_id.to_owned()));
    let id_idx = vals.len();
    vals.push(SqlValue::Text(id.tenant.clone()));
    let tenant_idx = vals.len();
    let mut where_sql = format!("\"id\" = ?{id_idx} AND \"tenant_id\" = ?{tenant_idx}");
    if let Some(owner) = id.owner() {
        vals.push(SqlValue::Text(owner.to_owned()));
        where_sql.push_str(&format!(" AND \"owner_id\" = ?{}", vals.len()));
    }
    let mut db = app
        .db
        .lock()
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "lock failed"))?;
    // 在同一交易及授權範圍內檢查舊狀態，避免並行寫入繞過轉移限制。
    let tx = db.transaction().map_err(map_db_err)?;
    let state = &entity["state"];
    if let Some(field) = state["field"].as_str() {
        if let Some(next) = obj.get(field) {
            let current: Option<String> = tx
                .query_row(
                    &format!("SELECT \"{field}\" FROM \"{entity_name}\" WHERE {where_sql}"),
                    params_from_iter(vals.iter()),
                    |row| row.get(0),
                )
                .optional()
                .map_err(map_db_err)?
                .ok_or_else(|| error(StatusCode::NOT_FOUND, "record not found"))?;
            let allowed = current.as_deref().is_some_and(|from| {
                next == from
                    || state["transitions"][from]
                        .as_array()
                        .is_some_and(|to| to.contains(next))
            });
            if !allowed {
                return Err(rule_error(entity, "state/transitions"));
            }
        }
    }
    let changed = tx
        .execute(
            &format!(
                "UPDATE \"{entity_name}\" SET {} WHERE {where_sql}",
                sets.join(",")
            ),
            params_from_iter(vals.iter()),
        )
        .map_err(|err| write_error(entity, err))?;
    tx.commit().map_err(map_db_err)?;
    if changed == 0 {
        return Err(error(StatusCode::NOT_FOUND, "record not found"));
    }
    Ok(Json(json!({ "id": record_id })))
}

pub fn delete_record(app: &App, entity_name: &str, record_id: &str) -> Response {
    find_entity(entity_name).ok_or_else(|| error(StatusCode::NOT_FOUND, "unknown entity"))?;
    let id = app.authorize(&format!("{entity_name}.delete"))?;
    if !is_uuid(record_id) {
        return Err(error(StatusCode::BAD_REQUEST, "invalid uuid"));
    }
    let mut vals = vec![
        SqlValue::Text(record_id.to_owned()),
        SqlValue::Text(id.tenant.clone()),
    ];
    let mut where_sql = "\"id\" = ?1 AND \"tenant_id\" = ?2".to_string();
    if let Some(owner) = id.owner() {
        vals.push(SqlValue::Text(owner.to_owned()));
        where_sql.push_str(&format!(" AND \"owner_id\" = ?{}", vals.len()));
    }
    let db = app
        .db
        .lock()
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "lock failed"))?;
    let changed = db
        .execute(
            &format!("DELETE FROM \"{entity_name}\" WHERE {where_sql}"),
            params_from_iter(vals.iter()),
        )
        .map_err(map_db_err)?;
    if changed == 0 {
        return Err(error(StatusCode::NOT_FOUND, "record not found"));
    }
    Ok(Json(json!({ "id": record_id })))
}

pub fn router(app: App) -> Router {
    let mut router = Router::new();
    if rules::enabled("sales_posting") {
        router = router.route(
            "/sales/confirm",
            axum::routing::post(
                |State(app): State<App>, Json(ids): Json<Vec<String>>| async move {
                    rules::confirm_sales(&app, ids)
                },
            ),
        );
    }
    router
        .route("/spec", get(|| async { Json(SPEC.clone()) }))
        .route(
            "/reports/{name}",
            get(
                |State(app): State<App>, Path(name): Path<String>, Query(query): Query<crate::reports::ReportQuery>| async move {
                    crate::reports::query_report(&app, &name, query)
                },
            ),
        )
        .route(
            "/permissions",
            get(|State(app): State<App>| async move { Json(app.permissions()) }),
        )
        .route(
            "/entities/{entity}",
            get(
                |State(app): State<App>, Path(entity): Path<String>, Query(f): Query<Filter>| async move {
                    list_records(&app, &entity, f)
                },
            )
            .post(
                |State(app): State<App>, Path(entity): Path<String>, Json(body): Json<Value>| async move {
                    create_record(&app, &entity, body)
                },
            ),
        )
        .route(
            "/entities/{entity}/{id}",
            axum::routing::put(
                |State(app): State<App>,
                 Path((entity, id)): Path<(String, String)>,
                 Json(body): Json<Value>| async move {
                    update_record(&app, &entity, &id, body)
                },
            )
            .delete(
                |State(app): State<App>, Path((entity, id)): Path<(String, String)>| async move {
                    delete_record(&app, &entity, &id)
                },
            ),
        )
        .with_state(app)
}
