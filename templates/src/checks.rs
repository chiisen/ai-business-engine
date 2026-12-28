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

#[tokio::test]
async fn revenue_rejects_period_totals_above_safe_integer() {
    use super::revenue::{Period, report};
    let app = app("manager");
    if app.authorize("revenue.read").is_err() {
        return;
    }
    let max = 9_007_199_254_740_991i64;
    {
        let db = app.db.lock().unwrap();
        db.execute("INSERT INTO orders(id,tenant_id,owner_id,amount,status,created_at) VALUES(?1,?1,?1,?2,'refunded','2026-02-01T00:00:00Z')", rusqlite::params![ID,max]).unwrap();
        for (key, kind, amount, time) in [
            ("a", "refunded", 2, "2026-02-01T00:00:00Z"),
            ("b", "captured", max, "2026-02-02T00:00:00Z"),
            ("b", "refunded", max, "2026-02-02T00:00:00Z"),
            ("c", "captured", 2, "2026-02-03T00:00:00Z"),
        ] {
            db.execute(
                "INSERT INTO ledger VALUES(?1,?1,?2,?3,?4,'TWD',?5)",
                rusqlite::params![ID, key, kind, amount, time],
            )
            .unwrap();
        }
    }
    let valid = report(
        &app,
        Period {
            start: "2026-02-02".into(),
            end: "2026-02-03".into(),
        },
    )
    .unwrap()
    .0;
    assert_eq!(valid["net"], 0);
    assert_eq!(valid["days"][0]["captured"], max);
    assert_eq!(valid["days"][0]["refunded"], max);
    for (start, end) in [(1, 3), (2, 4), (1, 4)] {
        let path = format!("/revenue?start=2026-02-{start:02}&end=2026-02-{end:02}");
        assert_eq!(send(&app, "GET", &path, "").await, 400);
    }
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

fn refund_event(key: &str, amount: i64, outcome: &str) -> super::payment::Event {
    let mut e = event(key, outcome);
    e.amount = amount;
    e.time = "2026-01-31T16:01:00Z".into();
    e
}
#[test]
fn refunds() {
    use super::payment::{refund, simulate};
    let a = checkout();
    if a.authorize("checkout.refund_mock").is_err()
        || a.authorize("checkout.simulate").is_err()
        || SPEC["payments"][0]["partial_refunds"] != true
    {
        return;
    }
    simulate(&a, event("pay", "success")).unwrap();
    let part = refund_event("part", 300, "success");
    refund(&a, part.clone()).unwrap();
    refund(&a, part).unwrap();
    assert!(refund(&a, refund_event("excess", 901, "success")).is_err());
    let r = super::revenue::report(
        &a,
        super::revenue::Period {
            start: "2026-01-31".into(),
            end: "2026-02-02".into(),
        },
    )
    .unwrap();
    assert_eq!(r.0["net"], 900);
    refund(&a, refund_event("hold", 600, "unknown")).unwrap();
    assert!(refund(&a, refund_event("blocked", 600, "success")).is_err());
    let mut failed = refund_event("hold", 600, "failed");
    failed.event = "resolved".into();
    refund(&a, failed).unwrap();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let workers = ["one", "two"].map(|key| {
        let a = a.clone();
        let b = barrier.clone();
        std::thread::spawn(move || {
            b.wait();
            refund(&a, refund_event(key, 600, "success")).is_ok()
        })
    });
    let results = workers.map(|w| w.join().unwrap());
    assert_eq!(results.iter().filter(|ok| **ok).count(), 1);
    assert_eq!(
        a.db.lock()
            .unwrap()
            .query_row(
                "SELECT sum(amount) FROM ledger WHERE kind='refunded'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        900
    );
}

#[test]
fn checkout_event_replay() {
    use super::payment::{Event, refund, simulate};
    let app = checkout();
    if app.authorize("checkout.simulate").is_err() || app.authorize("checkout.refund_mock").is_err()
    {
        return;
    }
    let other_order = "00000000-0000-0000-0000-000000000002";
    app.db.lock().unwrap().execute("INSERT INTO orders(id,tenant_id,owner_id,amount,status,created_at) VALUES(?1,?2,?2,1200,'pending','2026-01-31T15:00:00Z')", [other_order, ID]).unwrap();
    let earlier = "2026-01-31T15:50:00Z";
    for (is_refund, key) in [(false, "pay"), (true, "refund")] {
        let run = |event| {
            if is_refund {
                refund(&app, event)
            } else {
                simulate(&app, event)
            }
        };
        let original = event(key, "unknown");
        assert_eq!(run(original.clone()).unwrap().0["duplicate"], false);
        assert_eq!(run(original.clone()).unwrap().0["duplicate"], true);
        for conflict in [
            Event {
                order: other_order.into(),
                ..original.clone()
            },
            Event {
                key: "changed-key".into(),
                ..original.clone()
            },
            Event {
                amount: 1199,
                ..original.clone()
            },
            Event {
                currency: "USD".into(),
                ..original.clone()
            },
            Event {
                time: earlier.into(),
                ..original.clone()
            },
            Event {
                outcome: "success".into(),
                ..original.clone()
            },
        ] {
            assert_eq!(run(conflict).unwrap_err().0, 409);
        }
        let other_kind = if is_refund {
            simulate(&app, original.clone())
        } else {
            refund(&app, original.clone())
        };
        assert_eq!(other_kind.unwrap_err().0, 409);

        let confirmed = Event {
            event: format!("{key}-confirmed"),
            outcome: "success".into(),
            ..original.clone()
        };
        assert_eq!(run(confirmed.clone()).unwrap().0["duplicate"], false);
        assert_eq!(run(confirmed).unwrap().0["duplicate"], true);
        assert_eq!(run(original.clone()).unwrap().0["state"], "success");
        let late = Event {
            event: format!("{key}-late"),
            time: earlier.into(),
            outcome: "failed".into(),
            ..original
        };
        assert_eq!(run(late.clone()).unwrap().0["state"], "success");
        assert_eq!(run(late.clone()).unwrap().0["duplicate"], true);
        assert_eq!(
            run(Event {
                outcome: "success".into(),
                ..late
            })
            .unwrap_err()
            .0,
            409
        );
    }
    let db = app.db.lock().unwrap();
    let final_state: (String, i64, i64) = db.query_row("SELECT status,(SELECT count(*) FROM ledger),(SELECT count(*) FROM notifications) FROM orders WHERE id=?", [ID], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(final_state, ("refunded".into(), 2, 6));
}

#[test]
fn legacy_notification_cannot_be_verified() {
    use super::payment::{Event, simulate};
    let app = checkout();
    if app.authorize("checkout.simulate").is_err() {
        return;
    }
    {
        let db = app.db.lock().unwrap();
        db.execute(
            "INSERT INTO attempts VALUES(?1,'legacy',?1,'captured',1200,'TWD','unknown')",
            [ID],
        )
        .unwrap();
        db.execute("UPDATE orders SET status='unknown' WHERE id=?", [ID])
            .unwrap();
        db.execute(
            "INSERT INTO notifications(tenant_id,event,request_key) VALUES(?,'legacy','legacy')",
            [ID],
        )
        .unwrap();
    }
    let pending = event("legacy", "unknown");
    assert_eq!(simulate(&app, pending.clone()).unwrap_err().0, 409);
    let verified = Event {
        event: "verified".into(),
        outcome: "success".into(),
        ..pending
    };
    assert_eq!(simulate(&app, verified).unwrap().0["state"], "success");
}

#[tokio::test]
async fn refund_status_requires_authorized_refund_key() {
    use super::payment::{refund, simulate};
    let mut app = checkout();
    if app.authorize("checkout.refund_mock").is_err() || app.authorize("checkout.simulate").is_err()
    {
        return;
    }
    simulate(&app, event("pay", "success")).unwrap();
    refund(&app, refund_event("refund", 1200, "success")).unwrap();
    assert_eq!(send(&app, "GET", "/refund/refund", "").await, 200);
    assert_eq!(send(&app, "GET", "/refund/pay", "").await, 404);
    app.identity.as_mut().unwrap().tenant = "other".into();
    assert_eq!(send(&app, "GET", "/refund/refund", "").await, 404);
    app.identity = None;
    assert_eq!(send(&app, "GET", "/refund/refund", "").await, 403);
}

#[test]
fn export_denied() {
    let a = app("sales");
    if a.authorize("revenue.export").is_err() {
        let period = super::revenue::Period {
            start: "2026-01-01".into(),
            end: "2026-02-01".into(),
        };
        assert_eq!(super::export::file(&a, "xlsx", period).unwrap_err().0, 403);
    }
}

#[test]
fn optional_queries() {
    use super::analytics::{call, tools};
    use serde_json::json;
    let a = checkout();
    if SPEC["runtime_mcp"].get("tools").is_none() {
        assert!(tools(&a).is_empty());
        return;
    }
    if !tools(&a).iter().any(|t| t["name"] == "compare_periods") {
        return;
    }
    let p = json!({"start":"2026-01-31","end":"2026-02-02"});
    let comparison = call(&a, "compare_periods", &json!({"current":p,"previous":p})).unwrap();
    assert!(comparison["growth"].is_null());
    if tools(&a).iter().any(|t| t["name"] == "get_order") {
        assert_eq!(
            call(&a, "get_order", &json!({"id":ID})).unwrap()["id"],
            "****0001"
        );
    }
    if a.authorize("revenue.export").is_err() {
        assert!(call(&a, "export_report", &json!({"format":"csv","period":p})).is_err())
    }
    assert!(
        call(
            &a,
            "get_reconciliation_report",
            &json!({"start":"2026-01-01","end":"2026-02-01","tenant":"other"})
        )
        .is_err()
    );
}

#[test]
fn approval() {
    use super::{analytics::call, approval::review};
    use serde_json::json;
    let a = checkout();
    if a.authorize("checkout.request_refund").is_err() {
        return;
    }
    super::payment::simulate(&a, event("charge", "success")).unwrap();
    let mut reviewer = a.clone();
    reviewer.identity.as_mut().unwrap().role = "reviewer".into();
    let ask = |key: &str| {
        call(
            &a,
            "request_refund",
            &json!({"order":ID,"amount":300,"request_key":key,"currency":"TWD"}),
        )
        .unwrap()
    };
    ask("a");
    ask("a");
    assert!(review(&reviewer, "a", true).is_err());
    assert!(call(&a, "approve", &json!({})).is_err());
    reviewer.identity.as_mut().unwrap().user = "other".into();
    assert_eq!(review(&reviewer, "a", true).unwrap(), "approved");
    ask("b");
    assert_eq!(review(&reviewer, "b", false).unwrap(), "rejected");
    {
        let db = a.db.lock().unwrap();
        assert!(
            db.execute(
                "UPDATE refund_requests SET amount=600 WHERE request_key='a'",
                []
            )
            .is_err()
        );
        db.execute("INSERT INTO refund_requests VALUES(?,'c','charge',300,'TWD','original',NULL,0,'pending')",[ID]).unwrap();
    }
    assert_eq!(review(&reviewer, "c", true).unwrap(), "expired");
    let db = a.db.lock().unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM refund_audit", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        6
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM ledger", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn advanced_scope_and_export() {
    use super::{
        analytics::{call, tools},
        export,
        payment::{refund, simulate},
        revenue::Period,
    };
    use serde_json::json;
    let mut a = checkout();
    let enabled = tools(&a);
    if ![
        "get_dashboard",
        "get_reconciliation_report",
        "get_payment_statistics",
        "list_failed_payments",
    ]
    .iter()
    .all(|n| enabled.iter().any(|t| t["name"] == *n))
        || a.authorize("checkout.simulate").is_err()
        || a.authorize("checkout.refund_mock").is_err()
        || SPEC["payments"][0]["partial_refunds"] != true
    {
        return;
    }
    let period = json!({"start":"2026-01-31","end":"2026-02-02"});
    let _ = simulate(&a, event("failed", "failed")).unwrap();
    let _ = simulate(&a, event("pending", "unknown")).unwrap();
    let failed = call(&a, "list_failed_payments", &json!({})).unwrap();
    let stats = call(&a, "get_payment_statistics", &json!({})).unwrap();
    for state in ["failed", "unknown"] {
        assert!(
            failed["attempts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["state"] == state)
        );
        assert!(
            stats["groups"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["state"] == state && r["count"] == 1)
        );
    }
    let mut confirmation = event("pending", "success");
    confirmation.event = "confirmed".into();
    let _ = simulate(&a, confirmation).unwrap();
    let _ = refund(&a, refund_event("part", 300, "success")).unwrap();
    assert_eq!(call(&a, "get_dashboard", &period).unwrap()["net"], 900);
    let mismatches = |app: &App| {
        call(app, "get_reconciliation_report", &period).unwrap()["mismatches"]
            .as_i64()
            .unwrap()
    };
    assert_eq!(mismatches(&a), 0);
    {
        let db = a.db.lock().unwrap();
        db.execute("UPDATE ledger SET amount=301 WHERE kind='refunded'", [])
            .unwrap();
    }
    assert_eq!(mismatches(&a), 1);
    let other_period = json!({"start":"2026-01-31","end":"2026-02-01"});
    assert_eq!(
        call(&a, "get_reconciliation_report", &other_period).unwrap()["mismatches"],
        0
    );
    a.identity.as_mut().unwrap().tenant = "00000000-0000-0000-0000-000000000002".into();
    assert_eq!(mismatches(&a), 0);
    assert_eq!(call(&a, "get_dashboard", &period).unwrap()["net"], 0);
    a.identity.as_mut().unwrap().tenant = ID.into();
    a.db.lock()
        .unwrap()
        .execute("UPDATE ledger SET amount=300 WHERE kind='refunded'", [])
        .unwrap();
    a.identity.as_mut().unwrap().role = "exporter".into();
    if tools(&a).iter().any(|t| t["name"] == "export_report") {
        let response = call(
            &a,
            "export_report",
            &json!({"period":period,"format":"csv"}),
        )
        .unwrap();
        let expected = export::file(
            &a,
            "csv",
            Period {
                start: "2026-01-31".into(),
                end: "2026-02-02".into(),
            },
        )
        .unwrap();
        assert_eq!(response["bytes"], json!(expected));
    }
}
