use business_engine::parse;
use rusqlite::{Connection, TransactionBehavior, params};
use std::{path::Path, sync::Arc, thread};

const TENANT: &str = "00000000-0000-0000-0000-000000000001";
const PROD: &str = "00000000-0000-0000-0000-000000000101";

fn setup(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn.execute_batch(
        "CREATE TABLE products(
            id TEXT PRIMARY KEY,
            tenant_id TEXT NOT NULL,
            sku TEXT NOT NULL,
            name TEXT NOT NULL,
            stock INTEGER NOT NULL CHECK(stock >= 0),
            low_stock_threshold INTEGER NOT NULL CHECK(low_stock_threshold >= 0),
            UNIQUE(tenant_id, sku)
        ) STRICT;
        CREATE TABLE stock_movements(
            id TEXT PRIMARY KEY,
            tenant_id TEXT NOT NULL,
            product_id TEXT NOT NULL REFERENCES products(id),
            request_key TEXT NOT NULL,
            direction TEXT NOT NULL CHECK(direction IN ('in','out')),
            quantity INTEGER NOT NULL CHECK(quantity > 0),
            UNIQUE(tenant_id, request_key)
        ) STRICT;",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO products VALUES(?1,?2,'SKU-001','咖啡豆',0,5)",
        params![PROD, TENANT],
    )
    .unwrap();
}

fn move_stock(
    path: &Path,
    move_id: &str,
    key: &str,
    direction: &str,
    qty: i64,
) -> Result<i64, String> {
    if qty <= 0 {
        return Err("quantity must be positive".into());
    }
    let mut conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(|e| e.to_string())?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let delta = if direction == "in" { qty } else { -qty };
    tx.execute(
        "INSERT INTO stock_movements VALUES(?1,?2,?3,?4,?5,?6)",
        params![move_id, TENANT, PROD, key, direction, qty],
    )
    .map_err(|e| format!("movement failed: {e}"))?;
    let updated = tx
        .execute(
            "UPDATE products SET stock = stock + ?1 WHERE id = ?2 AND tenant_id = ?3 AND stock + ?1 >= 0",
            params![delta, PROD, TENANT],
        )
        .map_err(|e| e.to_string())?;
    if updated == 0 {
        return Err("insufficient stock".into());
    }
    let balance: i64 = tx
        .query_row("SELECT stock FROM products WHERE id = ?1", [PROD], |r| {
            r.get(0)
        })
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(balance)
}

#[test]
fn inventory_spec_and_concurrency() {
    let spec = parse(include_str!("../examples/inventory.json")).unwrap();
    assert_eq!(spec["project"], "inventory-app");
    assert_eq!(spec["entities"][0]["unique"][0], "sku");

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(dir.path().join("inv.sqlite"));
    setup(&db);

    // Duplicate SKU rejected
    let c = Connection::open(&*db).unwrap();
    assert!(
        c.execute(
            "INSERT INTO products VALUES('00000000-0000-0000-0000-000000000102',?1,'SKU-001','重複',0,5)",
            [TENANT]
        )
        .is_err()
    );
    drop(c);

    // In 10, out 7 => 3; duplicate key & negative rejected; oversell rejected
    assert_eq!(move_stock(&db, "m1", "k-in-10", "in", 10).unwrap(), 10);
    assert!(move_stock(&db, "m1-dup", "k-in-10", "in", 10).is_err());
    assert!(move_stock(&db, "m-neg", "k-neg", "in", -5).is_err());
    assert_eq!(move_stock(&db, "m2", "k-out-7", "out", 7).unwrap(), 3);
    assert!(move_stock(&db, "m-over", "k-over", "out", 4).is_err());

    // Low-stock filter matches stock <= threshold (3 <= 5)
    let c = Connection::open(&*db).unwrap();
    let low_count: i64 = c
        .query_row(
            "SELECT count(*) FROM products WHERE tenant_id=?1 AND stock <= low_stock_threshold",
            [TENANT],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(low_count, 1);
    drop(c);

    // Concurrent deduction: 2 threads try to deduct 2 from remaining stock 3 -> exactly 1 succeeds!
    let d1 = db.clone();
    let d2 = db.clone();
    let t1 = thread::spawn(move || move_stock(&d1, "mc1", "kc1", "out", 2));
    let t2 = thread::spawn(move || move_stock(&d2, "mc2", "kc2", "out", 2));
    let results = [t1.join().unwrap(), t2.join().unwrap()];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let c = Connection::open(&*db).unwrap();
    let final_stock: i64 = c
        .query_row("SELECT stock FROM products WHERE id=?1", [PROD], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(final_stock, 1);
}
