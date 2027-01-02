use matrix_app::{
    api::{App, Filter, Identity, create_record, delete_record, list_records, update_record},
    open,
    rules::confirm_sales,
};
use serde_json::{Value, json};
use std::sync::{Arc, Barrier, Mutex};

const START: &str = "2026-01-31T15:30:00Z";
const END: &str = "2026-01-31T16:30:00Z";

fn id(n: usize) -> String {
    format!("00000000-0000-0000-0000-{n:012}")
}

fn actor_for(app: &App, role: &str, tenant: usize, user: usize) -> App {
    App {
        db: app.db.clone(),
        identity: Some(Identity {
            role: role.into(),
            user: id(user),
            tenant: id(tenant),
        }),
    }
}

fn actor(app: &App, role: &str, user: usize) -> App {
    actor_for(app, role, 1, user)
}

fn add(app: &App, table: &str, n: usize, mut row: Value) {
    row["id"] = json!(id(n));
    assert_eq!(create_record(app, table, row).unwrap().0["id"], id(n));
}

fn rows(app: &App, table: &str) -> Vec<Value> {
    list_records(app, table, Filter::default()).unwrap().0["items"]
        .as_array()
        .unwrap()
        .clone()
}

fn database_with(tenants: &[usize]) -> App {
    let db = open(":memory:").unwrap();
    for tenant in tenants {
        db.execute("INSERT INTO tenants VALUES(?1)", [id(*tenant)])
            .unwrap();
    }
    App {
        db: Arc::new(Mutex::new(db)),
        identity: None,
    }
}

fn database() -> App {
    database_with(&[1])
}

fn race(app: &App, table: &str, make: impl Fn(usize) -> Value) {
    let barrier = Arc::new(Barrier::new(2));
    std::thread::scope(|scope| {
        let handles: Vec<_> = (51..53)
            .map(|n| {
                let row = make(n);
                let ready = barrier.clone();
                scope.spawn(move || {
                    ready.wait();
                    create_record(app, table, row)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        let rejected = results.into_iter().find_map(Result::err).unwrap();
        assert_eq!(rejected.0.as_u16(), 409);
    });
}

// 每個範本在專屬模組新增具名 #[test]；matrix.py 以「範本名::」篩選並記錄通過名稱。
mod inventory {
    use super::*;
    use axum::http::StatusCode;
    use matrix_app::reports::{ReportQuery, query_report};
    use rusqlite::params;

    fn setup() -> App {
        let db = open(":memory:").unwrap();
        for tenant in [1, 2] {
            db.execute("INSERT INTO tenants VALUES(?1)", [id(tenant)])
                .unwrap();
        }
        App {
            db: Arc::new(Mutex::new(db)),
            identity: None,
        }
    }

    fn product(app: &App, n: usize, stock: i64, threshold: i64) {
        add(
            app,
            "products",
            n,
            json!({
                "sku": format!("sku-{n}"),
                "name": format!("item-{n}"),
                "stock": stock,
                "low_stock_threshold": threshold
            }),
        );
    }

    fn movement(n: usize, product: usize, key: &str, direction: &str, quantity: i64) -> Value {
        json!({
            "id": id(n),
            "product_id": id(product),
            "request_key": key,
            "direction": direction,
            "quantity": quantity,
            "created_at": START
        })
    }

    fn stock(app: &App, product: usize) -> i64 {
        app.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT stock FROM products WHERE id=?1",
                params![id(product)],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn movement_count(app: &App) -> i64 {
        app.db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM stock_movements", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn inbound_increases_stock() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 5, 4);
        let created = create_record(
            &manager,
            "stock_movements",
            movement(11, 100, "in-1", "in", 3),
        )
        .unwrap();
        assert_eq!(created.0["id"], id(11));
        assert_eq!(stock(&root, 100), 8);
        assert_eq!(movement_count(&root), 1);
    }

    #[test]
    fn outbound_decreases_stock() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 5, 4);
        create_record(
            &manager,
            "stock_movements",
            movement(11, 100, "out-1", "out", 2),
        )
        .unwrap();
        assert_eq!(stock(&root, 100), 3);
        assert_eq!(movement_count(&root), 1);
    }

    #[test]
    fn replay_request_key_rejected_without_double_deduction() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 5, 4);
        create_record(
            &manager,
            "stock_movements",
            movement(11, 100, "out-1", "out", 2),
        )
        .unwrap();
        let error = create_record(
            &manager,
            "stock_movements",
            movement(12, 100, "out-1", "out", 2),
        )
        .unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(stock(&root, 100), 3);
        assert_eq!(movement_count(&root), 1);
    }

    #[test]
    fn insufficient_stock_rejected_without_movement() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 2, 1);
        let error = create_record(
            &manager,
            "stock_movements",
            movement(11, 100, "out-over", "out", 3),
        )
        .unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(stock(&root, 100), 2);
        assert_eq!(movement_count(&root), 0);
    }

    #[test]
    fn invalid_direction_and_quantity_rejected_without_movement() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 5, 4);
        for (n, direction, quantity) in [(11, "sideways", 1), (12, "in", 0), (13, "out", -2)] {
            let error = create_record(
                &manager,
                "stock_movements",
                movement(n, 100, &format!("bad-{n}"), direction, quantity),
            )
            .unwrap_err();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert_eq!(stock(&root, 100), 5);
            assert_eq!(movement_count(&root), 0);
        }
    }

    #[test]
    fn concurrent_deductions_never_oversell() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 3, 2);
        race(&manager, "stock_movements", |n| {
            movement(n, 100, &format!("race-{n}"), "out", 2)
        });
        assert_eq!(stock(&root, 100), 1);
        assert_eq!(movement_count(&root), 1);
    }

    #[test]
    fn low_stock_report_includes_threshold_and_excludes_above() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 4, 5);
        product(&manager, 101, 5, 5);
        product(&manager, 102, 6, 5);
        let report = query_report(
            &actor_for(&root, "report_reader", 1, 20),
            "low_stock",
            ReportQuery::default(),
        )
        .unwrap()
        .0;
        assert_eq!(
            report,
            json!({
                "count": 2,
                "groups": [{"key": "sku-100", "count": 1}, {"key": "sku-101", "count": 1}]
            })
        );
    }

    #[test]
    fn viewer_and_report_reader_cannot_create_movement() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 5, 4);
        for (role, n) in [("viewer", 20), ("report_reader", 21)] {
            let denied = actor_for(&root, role, 1, n);
            let error = create_record(
                &denied,
                "stock_movements",
                movement(30 + n, 100, &format!("denied-{n}"), "out", 1),
            )
            .unwrap_err();
            assert_eq!(error.0, StatusCode::FORBIDDEN);
        }
        assert_eq!(stock(&root, 100), 5);
        assert_eq!(movement_count(&root), 0);
    }

    #[test]
    fn manager_cannot_read_low_stock_report() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 5, 5);
        let denied = query_report(&manager, "low_stock", ReportQuery::default()).unwrap_err();
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
        let allowed = query_report(
            &actor_for(&root, "report_reader", 1, 20),
            "low_stock",
            ReportQuery::default(),
        )
        .unwrap()
        .0;
        assert_eq!(allowed["count"], 1);
        assert_eq!(stock(&root, 100), 5);
        assert_eq!(movement_count(&root), 0);
    }

    #[test]
    fn manager_cannot_update_product_stock_directly() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 5, 4);
        let denied =
            update_record(&manager, "products", &id(100), json!({"stock": 9})).unwrap_err();
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
        assert_eq!(stock(&root, 100), 5);
        assert_eq!(movement_count(&root), 0);
    }

    #[test]
    fn tenant_isolation_blocks_reads_and_cross_tenant_movement() {
        let root = setup();
        let manager_a = actor_for(&root, "manager", 1, 10);
        let manager_b = actor_for(&root, "manager", 2, 20);
        let reader_a = actor_for(&root, "report_reader", 1, 11);
        let reader_b = actor_for(&root, "report_reader", 2, 21);
        product(&manager_a, 100, 5, 4);
        create_record(
            &manager_a,
            "stock_movements",
            movement(11, 100, "a-out", "out", 2),
        )
        .unwrap();
        assert_eq!(rows(&manager_a, "products").len(), 1);
        assert_eq!(rows(&manager_a, "stock_movements").len(), 1);
        assert_eq!(
            query_report(&reader_a, "low_stock", ReportQuery::default())
                .unwrap()
                .0["count"],
            1
        );
        assert_eq!(rows(&manager_b, "products").len(), 0);
        assert_eq!(rows(&manager_b, "stock_movements").len(), 0);
        assert_eq!(
            query_report(&reader_b, "low_stock", ReportQuery::default())
                .unwrap()
                .0,
            json!({"count": 0, "groups": []})
        );
        let error = create_record(
            &manager_b,
            "stock_movements",
            movement(21, 100, "b-out", "out", 1),
        )
        .unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(stock(&root, 100), 3);
        assert_eq!(movement_count(&root), 1);
    }

    #[test]
    fn movements_cannot_be_updated_or_deleted() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        product(&manager, 100, 5, 4);
        create_record(
            &manager,
            "stock_movements",
            movement(11, 100, "out-1", "out", 2),
        )
        .unwrap();
        {
            let db = root.db.lock().unwrap();
            assert!(
                db.execute(
                    "UPDATE stock_movements SET quantity=1 WHERE id=?1",
                    params![id(11)]
                )
                .is_err()
            );
            assert!(
                db.execute("DELETE FROM stock_movements WHERE id=?1", params![id(11)])
                    .is_err()
            );
        }
        assert_eq!(stock(&root, 100), 3);
        assert_eq!(movement_count(&root), 1);
        let stored = rows(&manager, "stock_movements");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0]["quantity"], 2);
    }
}

mod inventory_mapped {
    use super::*;
    use axum::http::StatusCode;
    use matrix_app::reports::{ReportQuery, query_report};
    use rusqlite::params;

    fn setup() -> App {
        database_with(&[1, 2])
    }

    fn item(app: &App, n: usize, on_hand: i64, reorder_level: i64) {
        add(
            app,
            "items",
            n,
            json!({
                "sku": format!("sku-{n}"),
                "name": format!("item-{n}"),
                "on_hand": on_hand,
                "reorder_level": reorder_level
            }),
        );
    }

    fn movement(n: usize, item: usize, key: &str, flow: &str, units: i64) -> Value {
        json!({
            "id": id(n),
            "item_id": id(item),
            "idempotency_key": key,
            "flow": flow,
            "units": units,
            "created_at": START
        })
    }

    fn on_hand(app: &App, item: usize) -> i64 {
        app.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT on_hand FROM items WHERE id=?1",
                params![id(item)],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn ledger_count(app: &App) -> i64 {
        app.db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM item_ledger", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn renamed_stock_fields_apply_balance_and_reject_replay() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        item(&manager, 100, 5, 4);
        create_record(
            &manager,
            "item_ledger",
            movement(11, 100, "out-1", "out", 2),
        )
        .unwrap();
        assert_eq!(on_hand(&root, 100), 3);
        let error = create_record(
            &manager,
            "item_ledger",
            movement(12, 100, "out-1", "out", 2),
        )
        .unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(on_hand(&root, 100), 3);
        assert_eq!(ledger_count(&root), 1);
    }

    #[test]
    fn renamed_stock_concurrency_never_oversells() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        item(&manager, 100, 3, 2);
        race(&manager, "item_ledger", |n| {
            movement(n, 100, &format!("race-{n}"), "out", 2)
        });
        assert_eq!(on_hand(&root, 100), 1);
        assert_eq!(ledger_count(&root), 1);
    }

    #[test]
    fn renamed_stock_blocks_direct_update_and_cross_tenant_movement() {
        let root = setup();
        let manager_a = actor_for(&root, "manager", 1, 10);
        let manager_b = actor_for(&root, "manager", 2, 20);
        item(&manager_a, 100, 5, 4);
        create_record(
            &manager_a,
            "item_ledger",
            movement(11, 100, "a-out", "out", 2),
        )
        .unwrap();
        assert_eq!(rows(&manager_a, "items").len(), 1);
        assert_eq!(rows(&manager_a, "item_ledger").len(), 1);
        assert_eq!(rows(&manager_b, "items").len(), 0);
        assert_eq!(rows(&manager_b, "item_ledger").len(), 0);
        let error = create_record(
            &manager_b,
            "item_ledger",
            movement(21, 100, "b-out", "out", 1),
        )
        .unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        let update =
            update_record(&manager_a, "items", &id(100), json!({"on_hand": 9})).unwrap_err();
        assert_eq!(update.0, StatusCode::FORBIDDEN);
        assert_eq!(on_hand(&root, 100), 3);
        assert_eq!(ledger_count(&root), 1);
    }

    #[test]
    fn renamed_low_stock_report_uses_mapped_fields() {
        let root = setup();
        let manager = actor(&root, "manager", 10);
        item(&manager, 100, 4, 5);
        item(&manager, 101, 6, 5);
        let report = query_report(
            &actor_for(&root, "report_reader", 1, 20),
            "low_restock",
            ReportQuery::default(),
        )
        .unwrap()
        .0;
        assert_eq!(
            report,
            json!({"count": 1, "groups": [{"key": "sku-100", "count": 1}]})
        );
    }
}

mod crm {
    use super::*;
    use axum::http::StatusCode;
    use matrix_app::reports::{ReportQuery, query_report};
    use rusqlite::params;

    fn setup() -> App {
        database_with(&[1, 2])
    }

    fn customer(app: &App, n: usize, name: &str, email: &str, phone: &str) {
        add(
            app,
            "customers",
            n,
            json!({"name": name, "email": email, "phone": phone, "status": "active"}),
        );
    }

    fn follow_up(app: &App, n: usize, customer: usize, at: &str) {
        add(
            app,
            "follow_ups",
            n,
            json!({
                "customer_id": id(customer),
                "summary": format!("follow {n}"),
                "next_follow_up_at": at,
                "created_at": START
            }),
        );
    }

    fn count(app: &App, table: &str, tenant: usize) -> i64 {
        app.db
            .lock()
            .unwrap()
            .query_row(
                &format!("SELECT count(*) FROM \"{table}\" WHERE tenant_id=?1"),
                params![id(tenant)],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn sales_sees_only_own_customers_and_follow_ups() {
        let root = setup();
        let sales_a = actor_for(&root, "sales", 1, 10);
        let sales_b = actor_for(&root, "sales", 1, 11);
        let manager = actor_for(&root, "manager", 1, 12);
        let sales_c = actor_for(&root, "sales", 2, 20);
        customer(
            &sales_a,
            100,
            "Alice",
            "alice@example.invalid",
            "0912000001",
        );
        follow_up(&sales_a, 200, 100, END);
        customer(&sales_b, 110, "Bob", "bob@example.invalid", "0912000002");
        follow_up(&sales_b, 210, 110, END);
        customer(&manager, 120, "Mgr", "mgr@example.invalid", "0912000003");
        follow_up(&manager, 220, 120, END);
        customer(
            &sales_c,
            130,
            "Carol",
            "carol@example.invalid",
            "0912000004",
        );
        follow_up(&sales_c, 230, 130, END);
        let a_customers = rows(&sales_a, "customers");
        assert_eq!(a_customers.len(), 1);
        assert_eq!(a_customers[0]["id"], id(100));
        let a_follow_ups = rows(&sales_a, "follow_ups");
        assert_eq!(a_follow_ups.len(), 1);
        assert_eq!(a_follow_ups[0]["id"], id(200));
        assert_eq!(rows(&sales_b, "customers").len(), 1);
        assert_eq!(rows(&sales_b, "follow_ups").len(), 1);
        assert_eq!(rows(&sales_c, "customers").len(), 1);
        assert_eq!(rows(&sales_c, "follow_ups").len(), 1);
        let team_customers = rows(&manager, "customers");
        assert_eq!(team_customers.len(), 3);
        assert!(team_customers.iter().all(|row| row["tenant_id"] == id(1)));
        assert_eq!(rows(&manager, "follow_ups").len(), 3);
    }

    #[test]
    fn contact_information_masked_for_sales_but_visible_to_manager() {
        let root = setup();
        let sales = actor_for(&root, "sales", 1, 10);
        let manager = actor_for(&root, "manager", 1, 12);
        customer(&sales, 100, "Alice", "alice@example.invalid", "0912000001");
        let own = rows(&sales, "customers");
        assert_eq!(own.len(), 1);
        assert_eq!(own[0]["email"], "a***@example.invalid");
        assert!(own[0].get("phone").is_none());
        let all = rows(&manager, "customers");
        let target = all.iter().find(|row| row["id"] == id(100)).unwrap();
        assert_eq!(target["email"], "alice@example.invalid");
        assert_eq!(target["phone"], "0912000001");
    }

    #[test]
    fn email_search_cannot_infer_other_records_from_sales_hits() {
        let root = setup();
        let sales_a = actor_for(&root, "sales", 1, 10);
        let sales_b = actor_for(&root, "sales", 1, 11);
        let manager = actor_for(&root, "manager", 1, 12);
        customer(
            &sales_a,
            100,
            "Alice",
            "alice@example.invalid",
            "0912000001",
        );
        customer(&sales_b, 110, "Bob", "bob@example.invalid", "0912000002");
        for query in [
            "alice@example.invalid",
            "bob@example.invalid",
            "alice@example",
            "bob@example",
        ] {
            let hit = list_records(
                &sales_a,
                "customers",
                Filter {
                    q: Some(query.into()),
                    ..Default::default()
                },
            )
            .unwrap()
            .0;
            assert_eq!(hit["total"], 0, "unexpected email search hit for {query}");
        }
        let manager_hit = list_records(
            &manager,
            "customers",
            Filter {
                q: Some("alice@example.invalid".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .0;
        assert_eq!(manager_hit["total"], 1);
    }

    #[test]
    fn due_follow_ups_include_cutoff_and_exclude_later() {
        let root = setup();
        let sales = actor_for(&root, "sales", 1, 10);
        customer(&sales, 100, "Alice", "alice@example.invalid", "0912000001");
        follow_up(&sales, 200, 100, END);
        follow_up(&sales, 201, 100, "2026-01-31T16:30:01Z");
        follow_up(&sales, 202, 100, "2026-01-31T15:30:00Z");
        let reader = actor_for(&root, "report_reader", 1, 10);
        let due = query_report(
            &reader,
            "due",
            ReportQuery {
                at: Some(END.into()),
                group: None,
            },
        )
        .unwrap()
        .0;
        assert_eq!(
            due,
            json!({"count": 2, "groups": [{"key": id(100), "count": 2}]})
        );
        let earlier = query_report(
            &reader,
            "due",
            ReportQuery {
                at: Some("2026-01-31T15:30:00Z".into()),
                group: None,
            },
        )
        .unwrap()
        .0;
        assert_eq!(earlier["count"], 1);
    }

    #[test]
    fn cross_owner_and_cross_tenant_reads_and_writes_rejected() {
        let root = setup();
        let sales_a = actor_for(&root, "sales", 1, 10);
        let sales_b = actor_for(&root, "sales", 1, 11);
        let manager = actor_for(&root, "manager", 1, 12);
        let sales_c = actor_for(&root, "sales", 2, 20);
        customer(
            &sales_a,
            100,
            "Alice",
            "alice@example.invalid",
            "0912000001",
        );
        follow_up(&sales_a, 200, 100, END);
        customer(&sales_b, 110, "Bob", "bob@example.invalid", "0912000002");
        follow_up(&sales_b, 210, 110, END);
        customer(
            &sales_c,
            130,
            "Carol",
            "carol@example.invalid",
            "0912000004",
        );
        follow_up(&sales_c, 230, 130, END);
        let update_other =
            update_record(&sales_a, "customers", &id(110), json!({"name": "X"})).unwrap_err();
        assert_eq!(update_other.0, StatusCode::NOT_FOUND);
        let update_cross =
            update_record(&manager, "customers", &id(130), json!({"name": "X"})).unwrap_err();
        assert_eq!(update_cross.0, StatusCode::NOT_FOUND);
        let update_back =
            update_record(&sales_c, "customers", &id(100), json!({"name": "X"})).unwrap_err();
        assert_eq!(update_back.0, StatusCode::NOT_FOUND);
        let wrong_customer = create_record(
            &sales_c,
            "follow_ups",
            json!({
                "id": id(250),
                "customer_id": id(100),
                "summary": "cross",
                "next_follow_up_at": END,
                "created_at": START
            }),
        )
        .unwrap_err();
        assert_eq!(wrong_customer.0, StatusCode::BAD_REQUEST);
        assert_eq!(count(&root, "customers", 1), 2);
        assert_eq!(count(&root, "customers", 2), 1);
        assert_eq!(count(&root, "follow_ups", 1), 2);
        assert_eq!(count(&root, "follow_ups", 2), 1);
        let stored = rows(&sales_b, "customers");
        assert_eq!(stored[0]["id"], id(110));
        let stored_row = rows(&manager, "customers")
            .into_iter()
            .find(|row| row["id"] == id(100))
            .unwrap();
        assert_eq!(stored_row["name"], "Alice");
        assert_eq!(
            query_report(
                &actor_for(&root, "report_reader", 1, 10),
                "due",
                ReportQuery {
                    at: Some(END.into()),
                    group: None
                }
            )
            .unwrap()
            .0["count"],
            1
        );
        assert_eq!(
            query_report(
                &actor_for(&root, "report_reader", 2, 20),
                "due",
                ReportQuery {
                    at: Some(END.into()),
                    group: None
                }
            )
            .unwrap()
            .0["count"],
            1
        );
    }

    #[test]
    fn report_reader_cannot_create_or_read_customers() {
        let root = setup();
        let sales = actor_for(&root, "sales", 1, 10);
        customer(&sales, 100, "Alice", "alice@example.invalid", "0912000001");
        follow_up(&sales, 200, 100, END);
        let reader = actor_for(&root, "report_reader", 1, 10);
        let create_customer = create_record(
            &reader,
            "customers",
            json!({
                "id": id(300),
                "name": "X",
                "email": "x@example.invalid",
                "phone": "000",
                "status": "active"
            }),
        )
        .unwrap_err();
        assert_eq!(create_customer.0, StatusCode::FORBIDDEN);
        let create_follow_up = create_record(
            &reader,
            "follow_ups",
            json!({
                "id": id(301),
                "customer_id": id(100),
                "summary": "X",
                "next_follow_up_at": END,
                "created_at": START
            }),
        )
        .unwrap_err();
        assert_eq!(create_follow_up.0, StatusCode::FORBIDDEN);
        let list_customers = list_records(&reader, "customers", Filter::default()).unwrap_err();
        assert_eq!(list_customers.0, StatusCode::FORBIDDEN);
        let update_customer =
            update_record(&reader, "customers", &id(100), json!({"name": "X"})).unwrap_err();
        assert_eq!(update_customer.0, StatusCode::FORBIDDEN);
        assert_eq!(count(&root, "customers", 1), 1);
        assert_eq!(count(&root, "follow_ups", 1), 1);
        assert_eq!(rows(&sales, "customers")[0]["name"], "Alice");
    }

    #[test]
    fn sales_and_manager_cannot_read_due_report() {
        let root = setup();
        let sales = actor_for(&root, "sales", 1, 10);
        customer(&sales, 100, "Alice", "alice@example.invalid", "0912000001");
        follow_up(&sales, 200, 100, END);
        let query = || ReportQuery {
            at: Some(END.into()),
            group: None,
        };
        let allowed = query_report(&actor_for(&root, "report_reader", 1, 10), "due", query())
            .unwrap()
            .0;
        assert_eq!(allowed["count"], 1);
        for denied in [&sales, &actor_for(&root, "manager", 1, 12)] {
            let error = query_report(denied, "due", query()).unwrap_err();
            assert_eq!(error.0, StatusCode::FORBIDDEN);
        }
        assert_eq!(count(&root, "customers", 1), 1);
        assert_eq!(count(&root, "follow_ups", 1), 1);
        assert_eq!(rows(&sales, "customers")[0]["name"], "Alice");
    }

    #[test]
    fn masked_email_update_rejected_without_any_change() {
        let root = setup();
        let sales = actor_for(&root, "sales", 1, 10);
        let manager = actor_for(&root, "manager", 1, 12);
        customer(&sales, 100, "Alice", "alice@example.invalid", "0912000001");
        for (actor, email) in [
            (&sales, "a***@example.invalid"),
            (&sales, "b***@other.invalid"),
            (&sales, "***"),
            (&manager, "a***@example.invalid"),
        ] {
            let error = update_record(
                actor,
                "customers",
                &id(100),
                json!({"email": email, "name": "Changed", "phone": "0999999999"}),
            )
            .unwrap_err();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            let message = error.1.0["error"].as_str().unwrap();
            assert!(message.contains("masked email"));
            assert!(!message.contains("alice@example.invalid"));
            let stored = rows(&manager, "customers");
            assert_eq!(stored.len(), 1);
            assert_eq!(stored[0]["email"], "alice@example.invalid");
            assert_eq!(stored[0]["name"], "Alice");
            assert_eq!(stored[0]["phone"], "0912000001");
        }
        assert_eq!(count(&root, "customers", 1), 1);
    }

    #[test]
    fn normal_email_and_email_free_updates_succeed() {
        let root = setup();
        let sales = actor_for(&root, "sales", 1, 10);
        let manager = actor_for(&root, "manager", 1, 12);
        customer(&sales, 100, "Alice", "alice@example.invalid", "0912000001");
        update_record(
            &sales,
            "customers",
            &id(100),
            json!({"email": "alice2@example.invalid", "name": "Alice2"}),
        )
        .unwrap();
        let updated = rows(&manager, "customers");
        assert_eq!(updated[0]["email"], "alice2@example.invalid");
        assert_eq!(updated[0]["name"], "Alice2");
        update_record(&sales, "customers", &id(100), json!({"name": "Alice3"})).unwrap();
        let renamed = rows(&manager, "customers");
        assert_eq!(renamed[0]["email"], "alice2@example.invalid");
        assert_eq!(renamed[0]["name"], "Alice3");
        assert_eq!(count(&root, "customers", 1), 1);
    }

    #[test]
    fn duplicate_email_returns_409_without_leaking_owner_data_and_is_tenant_scoped() {
        let root = setup();
        let sales_a = actor_for(&root, "sales", 1, 10);
        let sales_b = actor_for(&root, "sales", 1, 11);
        let sales_c = actor_for(&root, "sales", 2, 20);
        let owner_b = id(11);
        let customer_b = id(110);
        customer(
            &sales_a,
            100,
            "Alice",
            "alice@example.invalid",
            "0912000001",
        );
        customer(&sales_b, 110, "Bob", "bob@example.invalid", "0912000002");
        let create = create_record(
            &sales_a,
            "customers",
            json!({
                "id": id(111),
                "name": "Probe",
                "email": "bob@example.invalid",
                "phone": "000",
                "status": "active"
            }),
        )
        .unwrap_err();
        assert_eq!(create.0, StatusCode::CONFLICT);
        let body = create.1.0.to_string();
        assert!(body.contains("unique constraint violation"));
        for leaked in [
            "Bob",
            "bob@example.invalid",
            owner_b.as_str(),
            customer_b.as_str(),
        ] {
            assert!(!body.contains(leaked), "error leaked {leaked}: {body}");
        }
        let update = update_record(
            &sales_a,
            "customers",
            &id(100),
            json!({"email": "bob@example.invalid", "name": "Changed"}),
        )
        .unwrap_err();
        assert_eq!(update.0, StatusCode::CONFLICT);
        let update_body = update.1.0.to_string();
        assert!(update_body.contains("unique constraint violation"));
        for leaked in [
            "Bob",
            "bob@example.invalid",
            owner_b.as_str(),
            customer_b.as_str(),
        ] {
            assert!(
                !update_body.contains(leaked),
                "error leaked {leaked}: {update_body}"
            );
        }
        let manager = actor_for(&root, "manager", 1, 12);
        let stored = rows(&manager, "customers");
        let alice = stored.iter().find(|row| row["id"] == id(100)).unwrap();
        assert_eq!(alice["email"], "alice@example.invalid");
        assert_eq!(alice["name"], "Alice");
        let bob = stored.iter().find(|row| row["id"] == id(110)).unwrap();
        assert_eq!(bob["email"], "bob@example.invalid");
        assert_eq!(bob["name"], "Bob");
        assert_eq!(count(&root, "customers", 1), 2);
        customer(
            &sales_c,
            130,
            "Carol",
            "alice@example.invalid",
            "0912000003",
        );
        assert_eq!(count(&root, "customers", 1), 2);
        assert_eq!(count(&root, "customers", 2), 1);
        let shared: i64 = root
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM customers WHERE email=?1",
                params!["alice@example.invalid"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(shared, 2);
    }
}

mod hr {
    use super::*;
    use axum::http::StatusCode;
    use rusqlite::params;

    fn setup() -> App {
        database_with(&[1, 2])
    }

    fn department(app: &App, n: usize, code: &str) {
        add(
            app,
            "departments",
            n,
            json!({"code": code, "name": format!("Dept {code}")}),
        );
    }

    fn employee(
        app: &App,
        n: usize,
        dept: usize,
        status: &str,
        title: &str,
        left_at: Option<&str>,
    ) {
        add(
            app,
            "employees",
            n,
            json!({
                "employee_code": format!("E{n}"),
                "name": format!("Name {n}"),
                "title": title,
                "department_id": id(dept),
                "status": status,
                "hired_at": START,
                "left_at": left_at
            }),
        );
    }

    fn count(app: &App, table: &str, tenant: usize) -> i64 {
        app.db
            .lock()
            .unwrap()
            .query_row(
                &format!("SELECT count(*) FROM \"{table}\" WHERE tenant_id=?1"),
                params![id(tenant)],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn hr_roster_includes_active_and_terminated_records() {
        let root = setup();
        let hr = actor_for(&root, "hr", 1, 99);
        department(&hr, 10, "D10");
        department(&hr, 11, "D11");
        employee(&hr, 20, 10, "active", "Engineer", None);
        employee(&hr, 21, 11, "active", "Analyst", None);
        employee(&hr, 22, 10, "terminated", "Former", Some(END));
        employee(&hr, 23, 10, "active", "Lead", None);
        assert_eq!(rows(&hr, "departments").len(), 2);
        let roster = rows(&hr, "employees");
        assert_eq!(roster.len(), 4);
        let terminated = roster.iter().find(|row| row["id"] == id(22)).unwrap();
        assert_eq!(terminated["status"], "terminated");
        assert_eq!(terminated["left_at"], END);
        let active = roster.iter().find(|row| row["id"] == id(20)).unwrap();
        assert_eq!(active["title"], "Engineer");
        assert_eq!(count(&root, "employees", 1), 4);
    }

    #[test]
    fn manager_sees_only_own_department_and_active_employees() {
        let root = setup();
        let hr = actor_for(&root, "hr", 1, 99);
        department(&hr, 10, "D10");
        department(&hr, 11, "D11");
        employee(&hr, 20, 10, "active", "Engineer", None);
        employee(&hr, 21, 11, "active", "Analyst", None);
        employee(&hr, 22, 10, "terminated", "Former", Some(END));
        employee(&hr, 23, 10, "active", "Lead", None);
        let manager = actor_for(&root, "manager", 1, 20);
        let departments = rows(&manager, "departments");
        assert_eq!(departments.len(), 1);
        assert_eq!(departments[0]["id"], id(10));
        let team = rows(&manager, "employees");
        assert_eq!(team.len(), 2);
        assert!(
            team.iter()
                .all(|row| row["department_id"] == id(10) && row["status"] == "active")
        );
        assert!(team.iter().any(|row| row["id"] == id(20)));
        assert!(team.iter().any(|row| row["id"] == id(23)));
        assert!(
            !team
                .iter()
                .any(|row| row["id"] == id(21) || row["id"] == id(22))
        );
    }

    #[test]
    fn employee_sees_only_self_without_restricted_fields() {
        let root = setup();
        let hr = actor_for(&root, "hr", 1, 99);
        department(&hr, 10, "D10");
        employee(&hr, 20, 10, "active", "Engineer", None);
        employee(&hr, 21, 10, "active", "Analyst", None);
        let employee = actor_for(&root, "employee", 1, 20);
        let visible = rows(&employee, "employees");
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0]["id"], id(20));
        assert_eq!(visible[0]["name"], "Name 20");
        assert!(visible[0].get("title").is_none());
        assert!(visible[0].get("left_at").is_none());
        let denied = list_records(&employee, "departments", Filter::default()).unwrap_err();
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn terminated_employee_cannot_query_roster() {
        let root = setup();
        let hr = actor_for(&root, "hr", 1, 99);
        department(&hr, 10, "D10");
        employee(&hr, 20, 10, "active", "Engineer", None);
        employee(&hr, 22, 10, "terminated", "Former", Some(END));
        let former = actor_for(&root, "employee", 1, 22);
        for entity in ["employees", "departments"] {
            let error = list_records(&former, entity, Filter::default()).unwrap_err();
            assert_eq!(error.0, StatusCode::FORBIDDEN);
        }
        assert_eq!(count(&root, "employees", 1), 2);
    }

    #[test]
    fn cross_department_and_cross_tenant_access_rejected() {
        let root = setup();
        let hr_a = actor_for(&root, "hr", 1, 99);
        let hr_b = actor_for(&root, "hr", 2, 98);
        department(&hr_a, 10, "D10");
        department(&hr_a, 11, "D11");
        employee(&hr_a, 20, 10, "active", "Engineer", None);
        employee(&hr_a, 21, 11, "active", "Analyst", None);
        department(&hr_b, 30, "D30");
        employee(&hr_b, 31, 30, "active", "Other", None);
        let roster_a = rows(&hr_a, "employees");
        assert_eq!(roster_a.len(), 2);
        assert!(roster_a.iter().all(|row| row["tenant_id"] == id(1)));
        let roster_b = rows(&hr_b, "employees");
        assert_eq!(roster_b.len(), 1);
        assert_eq!(roster_b[0]["id"], id(31));
        assert_eq!(rows(&hr_b, "departments").len(), 1);
        let update_a =
            update_record(&hr_a, "employees", &id(31), json!({"title": "hacked"})).unwrap_err();
        assert_eq!(update_a.0, StatusCode::NOT_FOUND);
        let update_b = update_record(&hr_b, "employees", &id(20), json!({"status": "terminated"}))
            .unwrap_err();
        assert_eq!(update_b.0, StatusCode::NOT_FOUND);
        let create_b = create_record(
            &hr_b,
            "employees",
            json!({
                "id": id(32),
                "employee_code": "E32",
                "name": "Cross",
                "title": "X",
                "department_id": id(10),
                "status": "active",
                "hired_at": START
            }),
        )
        .unwrap_err();
        assert_eq!(create_b.0, StatusCode::BAD_REQUEST);
        assert_eq!(count(&root, "employees", 1), 2);
        assert_eq!(count(&root, "employees", 2), 1);
        assert_eq!(
            rows(&hr_a, "employees")
                .into_iter()
                .find(|row| row["id"] == id(20))
                .unwrap()["status"],
            "active"
        );
        let manager_a = actor_for(&root, "manager", 1, 20);
        let team = rows(&manager_a, "employees");
        assert_eq!(team.len(), 1);
        assert_eq!(team[0]["id"], id(20));
        let manager_b = actor_for(&root, "manager", 2, 20);
        let denied = list_records(&manager_b, "employees", Filter::default()).unwrap_err();
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
    }

    #[test]
    fn employee_and_manager_cannot_create_or_update_employees() {
        let root = setup();
        let hr = actor_for(&root, "hr", 1, 99);
        department(&hr, 10, "D10");
        employee(&hr, 20, 10, "active", "Engineer", None);
        for (role, user) in [("employee", 20), ("manager", 20)] {
            let denied = actor_for(&root, role, 1, user);
            let create = create_record(
                &denied,
                "employees",
                json!({
                    "id": id(30),
                    "employee_code": "E30",
                    "name": "X",
                    "title": "X",
                    "department_id": id(10),
                    "status": "active",
                    "hired_at": START
                }),
            )
            .unwrap_err();
            assert_eq!(create.0, StatusCode::FORBIDDEN);
            let update = update_record(&denied, "employees", &id(20), json!({"title": "hacked"}))
                .unwrap_err();
            assert_eq!(update.0, StatusCode::FORBIDDEN);
            let create_department = create_record(
                &denied,
                "departments",
                json!({"id": id(30), "code": "D30", "name": "X"}),
            )
            .unwrap_err();
            assert_eq!(create_department.0, StatusCode::FORBIDDEN);
            let update_department =
                update_record(&denied, "departments", &id(10), json!({"name": "hacked"}))
                    .unwrap_err();
            assert_eq!(update_department.0, StatusCode::FORBIDDEN);
        }
        assert_eq!(count(&root, "employees", 1), 1);
        assert_eq!(count(&root, "departments", 1), 1);
        assert_eq!(rows(&hr, "employees")[0]["title"], "Engineer");
    }
}

mod erp {
    use super::*;
    use axum::http::StatusCode;
    use rusqlite::params;

    fn setup() -> App {
        database_with(&[1, 2])
    }

    fn supplier(app: &App, n: usize, code: &str) {
        add(
            app,
            "suppliers",
            n,
            json!({"code": code, "name": format!("Supplier {code}")}),
        );
    }

    fn product(app: &App, n: usize, stock: i64) {
        add(
            app,
            "products",
            n,
            json!({"sku": format!("SKU-{n}"), "name": format!("Item {n}"), "stock": stock}),
        );
    }

    fn sales_order(app: &App, n: usize, product: usize, quantity: i64, status: &str, key: &str) {
        add(
            app,
            "sales_orders",
            n,
            json!({
                "product_id": id(product),
                "quantity": quantity,
                "status": status,
                "request_key": key
            }),
        );
    }

    fn purchase_order(
        app: &App,
        n: usize,
        supplier: usize,
        product: usize,
        quantity: i64,
        status: &str,
        key: &str,
    ) {
        add(
            app,
            "purchase_orders",
            n,
            json!({
                "supplier_id": id(supplier),
                "product_id": id(product),
                "quantity": quantity,
                "status": status,
                "request_key": key
            }),
        );
    }

    fn stock(app: &App, product: usize) -> i64 {
        app.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT stock FROM products WHERE id=?1",
                params![id(product)],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn count(app: &App, table: &str, tenant: usize) -> i64 {
        app.db
            .lock()
            .unwrap()
            .query_row(
                &format!("SELECT count(*) FROM \"{table}\" WHERE tenant_id=?1"),
                params![id(tenant)],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn status_of(app: &App, table: &str, n: usize) -> String {
        app.db
            .lock()
            .unwrap()
            .query_row(
                &format!("SELECT status FROM \"{table}\" WHERE id=?1"),
                params![id(n)],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn draft_orders_do_not_change_stock() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        supplier(&operator, 11, "S11");
        product(&operator, 12, 5);
        purchase_order(&operator, 14, 11, 12, 7, "draft", "po-1");
        sales_order(&operator, 15, 12, 4, "draft", "sale-1");
        assert_eq!(stock(&root, 12), 5);
        assert_eq!(status_of(&root, "purchase_orders", 14), "draft");
        assert_eq!(status_of(&root, "sales_orders", 15), "draft");
        assert_eq!(count(&root, "sales_orders", 1), 1);
    }

    #[test]
    fn confirming_sales_deducts_stock() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        product(&operator, 12, 5);
        sales_order(&operator, 15, 12, 2, "draft", "sale-1");
        let result = confirm_sales(&operator, vec![id(15)]).unwrap().0;
        assert_eq!(result["confirmed"], 1);
        assert_eq!(stock(&root, 12), 3);
        assert_eq!(status_of(&root, "sales_orders", 15), "confirmed");
    }

    #[test]
    fn insufficient_item_rolls_back_entire_batch() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        product(&operator, 12, 5);
        product(&operator, 13, 5);
        sales_order(&operator, 15, 12, 4, "draft", "sale-1");
        sales_order(&operator, 16, 13, 6, "draft", "sale-2");
        let error = confirm_sales(&operator, vec![id(15), id(16)]).unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(stock(&root, 12), 5);
        assert_eq!(stock(&root, 13), 5);
        assert_eq!(status_of(&root, "sales_orders", 15), "draft");
        assert_eq!(status_of(&root, "sales_orders", 16), "draft");
        assert_eq!(count(&root, "sales_orders", 1), 2);
    }

    #[test]
    fn duplicate_confirm_does_not_double_deduct() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        product(&operator, 12, 5);
        sales_order(&operator, 15, 12, 2, "draft", "sale-1");
        confirm_sales(&operator, vec![id(15)]).unwrap();
        assert_eq!(stock(&root, 12), 3);
        let error = confirm_sales(&operator, vec![id(15)]).unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(stock(&root, 12), 3);
        assert_eq!(status_of(&root, "sales_orders", 15), "confirmed");
    }

    #[test]
    fn concurrent_confirms_never_oversell() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        product(&operator, 12, 5);
        sales_order(&operator, 15, 12, 4, "draft", "race-a");
        sales_order(&operator, 16, 12, 4, "draft", "race-b");
        let barrier = Arc::new(Barrier::new(2));
        let results: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = [15usize, 16]
                .into_iter()
                .map(|n| {
                    let ready = barrier.clone();
                    let app = operator.clone();
                    scope.spawn(move || {
                        ready.wait();
                        confirm_sales(&app, vec![id(n)])
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        let rejected = results.into_iter().find_map(Result::err).unwrap();
        assert_eq!(rejected.0, StatusCode::CONFLICT);
        assert_eq!(stock(&root, 12), 1);
        let db = root.db.lock().unwrap();
        let confirmed: i64 = db
            .query_row(
                "SELECT count(*) FROM sales_orders WHERE tenant_id=?1 AND status='confirmed'",
                params![id(1)],
                |row| row.get(0),
            )
            .unwrap();
        let drafts: i64 = db
            .query_row(
                "SELECT count(*) FROM sales_orders WHERE tenant_id=?1 AND status='draft'",
                params![id(1)],
                |row| row.get(0),
            )
            .unwrap();
        drop(db);
        assert_eq!(confirmed, 1);
        assert_eq!(drafts, 1);
    }

    #[test]
    fn reversal_adds_stock_only_once() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        product(&operator, 12, 5);
        sales_order(&operator, 15, 12, 4, "draft", "sale-1");
        confirm_sales(&operator, vec![id(15)]).unwrap();
        assert_eq!(stock(&root, 12), 1);
        update_record(
            &operator,
            "sales_orders",
            &id(15),
            json!({"status": "reversed"}),
        )
        .unwrap();
        assert_eq!(stock(&root, 12), 5);
        assert_eq!(status_of(&root, "sales_orders", 15), "reversed");
        let error = update_record(
            &operator,
            "sales_orders",
            &id(15),
            json!({"status": "reversed"}),
        )
        .unwrap_err();
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert_eq!(stock(&root, 12), 5);
    }

    #[test]
    fn duplicate_request_key_returns_409() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        supplier(&operator, 11, "S11");
        product(&operator, 12, 5);
        sales_order(&operator, 15, 12, 1, "draft", "dup-sale");
        let duplicate_sale = create_record(
            &operator,
            "sales_orders",
            json!({
                "id": id(16),
                "product_id": id(12),
                "quantity": 1,
                "status": "draft",
                "request_key": "dup-sale"
            }),
        )
        .unwrap_err();
        assert_eq!(duplicate_sale.0, StatusCode::CONFLICT);
        purchase_order(&operator, 21, 11, 12, 1, "draft", "dup-po");
        let duplicate_purchase = create_record(
            &operator,
            "purchase_orders",
            json!({
                "id": id(22),
                "supplier_id": id(11),
                "product_id": id(12),
                "quantity": 1,
                "status": "draft",
                "request_key": "dup-po"
            }),
        )
        .unwrap_err();
        assert_eq!(duplicate_purchase.0, StatusCode::CONFLICT);
        assert_eq!(count(&root, "sales_orders", 1), 1);
        assert_eq!(count(&root, "purchase_orders", 1), 1);
        assert_eq!(stock(&root, 12), 5);
    }

    #[test]
    fn non_draft_order_creation_rejected() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        supplier(&operator, 11, "S11");
        product(&operator, 12, 5);
        for (n, status) in [(15, "confirmed"), (16, "approved")] {
            let error = create_record(
                &operator,
                "sales_orders",
                json!({
                    "id": id(n),
                    "product_id": id(12),
                    "quantity": 1,
                    "status": status,
                    "request_key": format!("bad-sale-{n}")
                }),
            )
            .unwrap_err();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
        }
        let error = create_record(
            &operator,
            "purchase_orders",
            json!({
                "id": id(21),
                "supplier_id": id(11),
                "product_id": id(12),
                "quantity": 1,
                "status": "confirmed",
                "request_key": "bad-po"
            }),
        )
        .unwrap_err();
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert_eq!(count(&root, "sales_orders", 1), 0);
        assert_eq!(count(&root, "purchase_orders", 1), 0);
        assert_eq!(stock(&root, 12), 5);
    }

    #[test]
    fn purchase_order_cannot_be_self_approved() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        supplier(&operator, 11, "S11");
        product(&operator, 12, 5);
        purchase_order(&operator, 14, 11, 12, 7, "draft", "po-1");
        for status in ["confirmed", "approved"] {
            let error = update_record(
                &operator,
                "purchase_orders",
                &id(14),
                json!({"status": status}),
            )
            .unwrap_err();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert_eq!(status_of(&root, "purchase_orders", 14), "draft");
            assert_eq!(stock(&root, 12), 5);
        }
    }

    #[test]
    fn cross_tenant_confirm_and_update_rejected() {
        let root = setup();
        let operator_a = actor_for(&root, "operator", 1, 10);
        let operator_b = actor_for(&root, "operator", 2, 20);
        supplier(&operator_a, 11, "S11");
        product(&operator_a, 12, 5);
        sales_order(&operator_a, 15, 12, 2, "draft", "a-sale");
        supplier(&operator_b, 21, "S21");
        product(&operator_b, 22, 5);
        sales_order(&operator_b, 25, 22, 2, "draft", "b-sale");
        let cross_confirm = confirm_sales(&operator_b, vec![id(15)]).unwrap_err();
        assert_eq!(cross_confirm.0, StatusCode::CONFLICT);
        assert_eq!(stock(&root, 12), 5);
        assert_eq!(status_of(&root, "sales_orders", 15), "draft");
        let cross_update = update_record(
            &operator_b,
            "sales_orders",
            &id(15),
            json!({"status": "reversed"}),
        )
        .unwrap_err();
        assert_eq!(cross_update.0, StatusCode::NOT_FOUND);
        let cross_create = create_record(
            &operator_b,
            "sales_orders",
            json!({
                "id": id(26),
                "product_id": id(12),
                "quantity": 1,
                "status": "draft",
                "request_key": "cross"
            }),
        )
        .unwrap_err();
        assert_eq!(cross_create.0, StatusCode::BAD_REQUEST);
        assert_eq!(
            confirm_sales(&operator_a, vec![id(25)]).unwrap_err().0,
            StatusCode::CONFLICT
        );
        confirm_sales(&operator_a, vec![id(15)]).unwrap();
        assert_eq!(stock(&root, 12), 3);
        assert_eq!(stock(&root, 22), 5);
        assert_eq!(status_of(&root, "sales_orders", 25), "draft");
        assert_eq!(count(&root, "sales_orders", 1), 1);
        assert_eq!(count(&root, "sales_orders", 2), 1);
    }

    #[test]
    fn role_without_permission_cannot_write_or_confirm() {
        let root = setup();
        let operator = actor_for(&root, "operator", 1, 10);
        let denied = actor_for(&root, "viewer", 1, 30);
        supplier(&operator, 11, "S11");
        product(&operator, 12, 5);
        sales_order(&operator, 15, 12, 2, "draft", "sale-1");
        purchase_order(&operator, 14, 11, 12, 7, "draft", "po-1");
        let create = create_record(
            &denied,
            "sales_orders",
            json!({
                "id": id(16),
                "product_id": id(12),
                "quantity": 1,
                "status": "draft",
                "request_key": "denied"
            }),
        )
        .unwrap_err();
        assert_eq!(create.0, StatusCode::FORBIDDEN);
        let update = update_record(
            &denied,
            "sales_orders",
            &id(15),
            json!({"status": "reversed"}),
        )
        .unwrap_err();
        assert_eq!(update.0, StatusCode::FORBIDDEN);
        let confirm = confirm_sales(&denied, vec![id(15)]).unwrap_err();
        assert_eq!(confirm.0, StatusCode::FORBIDDEN);
        assert_eq!(stock(&root, 12), 5);
        assert_eq!(status_of(&root, "sales_orders", 15), "draft");
        assert_eq!(count(&root, "sales_orders", 1), 1);
    }
}

mod booking {
    use super::*;
    use axum::http::StatusCode;
    use rusqlite::params;

    fn setup() -> App {
        database_with(&[1, 2])
    }

    fn resource(app: &App, n: usize, code: &str) {
        add(
            app,
            "resources",
            n,
            json!({
                "code": code,
                "name": format!("Room {code}"),
                "duration_minutes": 60
            }),
        );
    }

    fn booking(app: &App, n: usize, resource: usize, start: &str, end: &str, status: &str) {
        add(
            app,
            "bookings",
            n,
            json!({
                "resource_id": id(resource),
                "start_at": start,
                "end_at": end,
                "status": status
            }),
        );
    }

    fn count(app: &App, table: &str, tenant: usize) -> i64 {
        app.db
            .lock()
            .unwrap()
            .query_row(
                &format!("SELECT count(*) FROM \"{table}\" WHERE tenant_id=?1"),
                params![id(tenant)],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn booking_status(app: &App, n: usize) -> String {
        app.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT status FROM bookings WHERE id=?1",
                params![id(n)],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn taipei_cross_day_slot_and_adjacent_slot_allowed() {
        let root = setup();
        let admin = actor_for(&root, "admin", 1, 10);
        resource(&admin, 10, "R10");
        booking(&admin, 11, 10, START, END, "booked");
        {
            let db = root.db.lock().unwrap();
            let local: (String, String) = db
                .query_row(
                    "SELECT date(start_at,'+8 hours'), date(end_at,'+8 hours') FROM bookings WHERE id=?1",
                    params![id(11)],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(local, ("2026-01-31".into(), "2026-02-01".into()));
        }
        booking(&admin, 12, 10, END, "2026-01-31T17:30:00Z", "booked");
        let all = rows(&admin, "bookings");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0]["id"], id(11));
        assert_eq!(all[1]["id"], id(12));
        assert_eq!(count(&root, "bookings", 1), 2);
    }

    #[test]
    fn overlapping_slot_rejected() {
        let root = setup();
        let admin = actor_for(&root, "admin", 1, 10);
        resource(&admin, 10, "R10");
        booking(&admin, 11, 10, START, END, "booked");
        let error = create_record(
            &admin,
            "bookings",
            json!({
                "id": id(12),
                "resource_id": id(10),
                "start_at": "2026-01-31T16:00:00Z",
                "end_at": "2026-01-31T17:00:00Z",
                "status": "booked"
            }),
        )
        .unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(count(&root, "bookings", 1), 1);
        booking(&admin, 13, 10, END, "2026-01-31T17:30:00Z", "booked");
        let update = update_record(
            &admin,
            "bookings",
            &id(13),
            json!({"start_at": "2026-01-31T16:00:00Z", "end_at": "2026-01-31T17:00:00Z"}),
        )
        .unwrap_err();
        assert_eq!(update.0, StatusCode::CONFLICT);
        let stored = rows(&admin, "bookings");
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[1]["start_at"], END);
        assert_eq!(stored[1]["end_at"], "2026-01-31T17:30:00Z");
    }

    #[test]
    fn concurrent_booking_same_slot_allows_one_success() {
        let root = setup();
        let admin = actor_for(&root, "admin", 1, 10);
        resource(&admin, 10, "R10");
        race(&admin, "bookings", |n| {
            json!({
                "id": id(n),
                "resource_id": id(10),
                "start_at": START,
                "end_at": END,
                "status": "booked"
            })
        });
        let all = rows(&admin, "bookings");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0]["status"], "booked");
        assert_eq!(count(&root, "bookings", 1), 1);
    }

    #[test]
    fn cancelled_slot_can_be_rebooked() {
        let root = setup();
        let admin = actor_for(&root, "admin", 1, 10);
        resource(&admin, 10, "R10");
        booking(&admin, 11, 10, START, END, "booked");
        update_record(&admin, "bookings", &id(11), json!({"status": "cancelled"})).unwrap();
        assert_eq!(booking_status(&root, 11), "cancelled");
        booking(&admin, 12, 10, START, END, "booked");
        assert_eq!(booking_status(&root, 12), "booked");
        assert_eq!(count(&root, "bookings", 1), 2);
        let booked: i64 = root
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM bookings WHERE tenant_id=?1 AND status='booked'",
                params![id(1)],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(booked, 1);
    }

    #[test]
    fn invalid_time_range_rejected() {
        let root = setup();
        let admin = actor_for(&root, "admin", 1, 10);
        resource(&admin, 10, "R10");
        for (n, start, end) in [(11, END, END), (12, END, START)] {
            let error = create_record(
                &admin,
                "bookings",
                json!({
                    "id": id(n),
                    "resource_id": id(10),
                    "start_at": start,
                    "end_at": end,
                    "status": "booked"
                }),
            )
            .unwrap_err();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
        }
        assert_eq!(count(&root, "bookings", 1), 0);
    }

    #[test]
    fn customer_sees_only_own_bookings() {
        let root = setup();
        let admin = actor_for(&root, "admin", 1, 10);
        let customer_a = actor_for(&root, "customer", 1, 20);
        let customer_b = actor_for(&root, "customer", 1, 21);
        resource(&admin, 10, "R10");
        booking(&customer_a, 11, 10, START, END, "booked");
        booking(&customer_b, 12, 10, END, "2026-01-31T17:30:00Z", "booked");
        let own_a = rows(&customer_a, "bookings");
        assert_eq!(own_a.len(), 1);
        assert_eq!(own_a[0]["id"], id(11));
        let own_b = rows(&customer_b, "bookings");
        assert_eq!(own_b.len(), 1);
        assert_eq!(own_b[0]["id"], id(12));
        assert_eq!(rows(&admin, "bookings").len(), 2);
        let update = update_record(
            &customer_a,
            "bookings",
            &id(12),
            json!({"status": "cancelled"}),
        )
        .unwrap_err();
        assert_eq!(update.0, StatusCode::NOT_FOUND);
        assert_eq!(booking_status(&root, 12), "booked");
        update_record(
            &customer_a,
            "bookings",
            &id(11),
            json!({"status": "cancelled"}),
        )
        .unwrap();
        assert_eq!(booking_status(&root, 11), "cancelled");
        assert_eq!(count(&root, "bookings", 1), 2);
    }

    #[test]
    fn cross_tenant_access_rejected() {
        let root = setup();
        let admin_a = actor_for(&root, "admin", 1, 10);
        let admin_b = actor_for(&root, "admin", 2, 20);
        resource(&admin_a, 10, "RA");
        booking(&admin_a, 11, 10, START, END, "booked");
        resource(&admin_b, 20, "RB");
        booking(&admin_b, 21, 20, START, END, "booked");
        assert_eq!(rows(&admin_a, "bookings").len(), 1);
        assert_eq!(rows(&admin_b, "bookings").len(), 1);
        assert_eq!(rows(&admin_a, "resources").len(), 1);
        assert_eq!(rows(&admin_b, "resources").len(), 1);
        let update = update_record(
            &admin_b,
            "bookings",
            &id(11),
            json!({"status": "cancelled"}),
        )
        .unwrap_err();
        assert_eq!(update.0, StatusCode::NOT_FOUND);
        let delete = delete_record(&admin_b, "bookings", &id(11)).unwrap_err();
        assert_eq!(delete.0, StatusCode::NOT_FOUND);
        let create = create_record(
            &admin_b,
            "bookings",
            json!({
                "id": id(22),
                "resource_id": id(10),
                "start_at": "2026-01-31T17:30:00Z",
                "end_at": "2026-01-31T18:30:00Z",
                "status": "booked"
            }),
        )
        .unwrap_err();
        assert_eq!(create.0, StatusCode::BAD_REQUEST);
        assert_eq!(booking_status(&root, 11), "booked");
        assert_eq!(count(&root, "bookings", 1), 1);
        assert_eq!(count(&root, "bookings", 2), 1);
    }

    #[test]
    fn customer_and_unknown_roles_cannot_manage_resources() {
        let root = setup();
        let admin = actor_for(&root, "admin", 1, 10);
        let customer = actor_for(&root, "customer", 1, 20);
        let unknown = actor_for(&root, "viewer", 1, 30);
        resource(&admin, 10, "R10");
        booking(&admin, 11, 10, START, END, "booked");
        let create_resource = create_record(
            &customer,
            "resources",
            json!({"id": id(20), "code": "R20", "name": "X", "duration_minutes": 30}),
        )
        .unwrap_err();
        assert_eq!(create_resource.0, StatusCode::FORBIDDEN);
        let update_resource =
            update_record(&customer, "resources", &id(10), json!({"name": "X"})).unwrap_err();
        assert_eq!(update_resource.0, StatusCode::FORBIDDEN);
        let delete_booking = delete_record(&customer, "bookings", &id(11)).unwrap_err();
        assert_eq!(delete_booking.0, StatusCode::FORBIDDEN);
        let unknown_list = list_records(&unknown, "bookings", Filter::default()).unwrap_err();
        assert_eq!(unknown_list.0, StatusCode::FORBIDDEN);
        let unknown_create = create_record(
            &unknown,
            "bookings",
            json!({
                "id": id(12),
                "resource_id": id(10),
                "start_at": END,
                "end_at": "2026-01-31T17:30:00Z",
                "status": "booked"
            }),
        )
        .unwrap_err();
        assert_eq!(unknown_create.0, StatusCode::FORBIDDEN);
        assert_eq!(count(&root, "resources", 1), 1);
        assert_eq!(count(&root, "bookings", 1), 1);
    }
}
