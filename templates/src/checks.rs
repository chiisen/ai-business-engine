use super::api::*;
use axum::{body::Body, http::Request};
use tower::ServiceExt;
pub const ID: &str = "00000000-0000-0000-0000-000000000001";
fn app(role: &str) -> App {
    let db = super::open(":memory:").unwrap();
    db.execute("INSERT INTO tenants VALUES(?)", [ID]).unwrap();
    App {
        db: std::sync::Arc::new(std::sync::Mutex::new(db)),
        identity: Some(Identity {
            role: role.into(),
            tenant: ID.into(),
            user: ID.into(),
        }),
    }
}
async fn send(app: &App, method: &str, path: &str, data: &str) -> u16 {
    let req = Request::builder()
        .uri(path)
        .method(method)
        .header("content-type", "application/json")
        .body(Body::from(data.to_string()))
        .unwrap();
    router(app.clone())
        .oneshot(req)
        .await
        .unwrap()
        .status()
        .as_u16()
}
#[tokio::test]
async fn routes() {
    let mut a = app("manager");
    if !a.identity.as_ref().unwrap().allows("orders.list") {
        return;
    }
    assert_eq!(send(&a, "GET", "/orders?page=0", "").await, 400);
    assert_eq!(send(&a, "GET", "/orders?page=1&q=%27", "").await, 200);
    let path = format!("/orders/{ID}");
    let valid = r#"{"amount":1200}"#;
    if ["create", "update", "delete"]
        .iter()
        .all(|op| a.identity.as_ref().unwrap().allows(&format!("orders.{op}")))
    {
        assert_eq!(send(&a, "POST", &path, r#"{"amount":-1}"#).await, 400);
        assert_eq!(send(&a, "POST", &path, valid).await, 200);
        assert_eq!(
            list_orders(&a, Filter::default()).unwrap().0["orders"][0]["amount"],
            1200
        );
        assert_eq!(send(&a, "PUT", &path, r#"{"amount":300}"#).await, 200);
        assert_eq!(
            list_orders(&a, Filter::default()).unwrap().0["orders"][0]["amount"],
            300
        );
        assert_eq!(send(&a, "DELETE", &path, "").await, 200);
        assert_eq!(
            list_orders(&a, Filter::default()).unwrap().0["orders"],
            serde_json::json!([])
        );
        a.identity = None;
        assert_eq!(send(&a, "POST", &path, valid).await, 403);
    } else if !SPEC["roles"].as_object().unwrap().values().any(|r| {
        r["allow"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "orders.create")
    }) {
        assert_ne!(send(&a, "POST", &path, valid).await, 200);
    }
    a.identity = None;
    assert_eq!(send(&a, "GET", "/orders", "").await, 403);
}

#[tokio::test]
async fn scope() {
    let mut a = app("sales");
    if SPEC["roles"]["sales"]["scope"] != "owned" || SPEC["roles"]["manager"]["scope"] != "tenant" {
        return;
    }
    let other = "00000000-0000-0000-0000-000000000002";
    let foreign = "00000000-0000-0000-0000-000000000003";
    {
        let db = a.db.lock().unwrap();
        db.execute("INSERT INTO tenants VALUES(?)", [foreign])
            .unwrap();
        for (key, tenant, user) in [(ID, ID, ID), (other, ID, other), (foreign, foreign, ID)] {
            db.execute("INSERT INTO orders(id,tenant_id,owner_id,amount,status,created_at) VALUES(?,?,?,1,'pending','2026-01-01T00:00:00Z')",[key,tenant,user]).unwrap();
        }
    }
    let count = |app: &App, id: Option<&str>| {
        list_orders(
            app,
            Filter {
                id: id.map(String::from),
                ..Default::default()
            },
        )
        .unwrap()
        .0["total"]
            .clone()
    };
    assert_eq!(count(&a, None), 1);
    assert_eq!(count(&a, Some(other)), 0);
    assert_eq!(count(&a, Some(foreign)), 0);
    assert!(a.runtime("checkout.simulate").is_err());
    assert!(a.runtime("revenue.read").is_err());
    assert_eq!(
        send(&a, "GET", "/orders?role=manager&tenant=other", "").await,
        400
    );
    a.identity.as_mut().unwrap().role = "manager".into();
    assert_eq!(count(&a, None), 2);
    assert_eq!(count(&a, Some(foreign)), 0);
    a.identity.as_mut().unwrap().role = "undefined".into();
    assert!(a.runtime("orders.list").is_err());
    a.identity = None;
    assert!(list_orders(&a, Filter::default()).is_err());
}

#[test]
fn month_boundary() {
    use super::revenue::*;
    let mut a = app("manager");
    if a.authorize("revenue.read").is_err() {
        return;
    }
    {
        let db = a.db.lock().unwrap();
        db.execute("INSERT INTO orders(id,tenant_id,owner_id,amount,status,created_at) VALUES(?1,?1,?1,1200,'paid','2026-01-01T00:00:00Z')",[ID]).unwrap();
        for (key, kind, amount, currency, time) in [
            ("a", "captured", 1200, "TWD", "2026-01-31T15:59:00Z"),
            ("a", "captured", 1200, "TWD", "2026-01-31T15:59:00Z"),
            ("b", "refunded", 300, "TWD", "2026-01-31T16:01:00Z"),
            ("c", "captured", 10, "USD", "2026-01-31T15:59:00Z"),
            ("d", "captured", 10, "TWD", "2026-02-01T16:00:00Z"),
        ] {
            db.execute(
                "INSERT INTO ledger VALUES(?1,?1,?2,?3,?4,?5,?6) ON CONFLICT DO NOTHING",
                rusqlite::params![ID, key, kind, amount, currency, time],
            )
            .unwrap();
        }
    }
    let period = || Period {
        start: "2026-01-31".into(),
        end: "2026-02-02".into(),
    };
    let r = report(&a, period()).unwrap().0;
    assert_eq!(r["net"], 900);
    assert_eq!(r["days"][0]["net"], 1200);
    assert_eq!(r["days"][1]["net"], -300);
    a.db.lock().unwrap().execute("INSERT INTO ledger VALUES(?1,?1,'overflow','captured',9223372036854775807,'TWD','2026-01-31T15:59:00Z')",[ID]).unwrap();
    assert!(report(&a, period()).is_err());
    a.identity.as_mut().unwrap().role = "sales".into();
    assert_eq!(report(&a, period()).unwrap_err().0, 403);
}

fn checkout() -> App {
    let a = app("manager");
    a.db.lock().unwrap().execute("INSERT INTO orders(id,tenant_id,owner_id,amount,status,created_at) VALUES(?1,?1,?1,1200,'pending','2026-01-31T15:00:00Z')",[ID]).unwrap();
    a
}
fn event(key: &str, outcome: &str) -> super::payment::Event {
    super::payment::Event {
        order: ID.into(),
        key: key.into(),
        event: key.into(),
        amount: 1200,
        currency: "TWD".into(),
        outcome: outcome.into(),
        time: "2026-01-31T15:59:00Z".into(),
    }
}
#[test]
fn payments() {
    use super::payment::simulate;
    let a = checkout();
    if a.authorize("checkout.simulate").is_err() {
        return;
    }
    let run = |e| simulate(&a, e);
    run(event("first", "failed")).unwrap();
    run(event("second", "unknown")).unwrap();
    assert!(run(event("retry", "success")).is_err());
    let mut e = event("second", "success");
    e.event = "confirmed".into();
    run(e.clone()).unwrap();
    run(e.clone()).unwrap();
    e.event = "late".into();
    e.outcome = "failed".into();
    assert_eq!(run(e.clone()).unwrap().0["state"], "success");
    e.amount = 10;
    assert!(run(e).is_err());
    assert_eq!(
        a.db.lock()
            .unwrap()
            .query_row("SELECT sum(amount) FROM ledger", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1200
    );
    let b = checkout();
    b.db.lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON ledger BEGIN SELECT RAISE(ABORT,'test'); END;",
        )
        .unwrap();
    assert!(simulate(&b, event("fail", "success")).is_err());
    let db = b.db.lock().unwrap();
    assert_eq!(
        db.query_row("SELECT status FROM orders", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "pending"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM attempts", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}
