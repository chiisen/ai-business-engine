use business_engine::parse;
use rusqlite::{Connection, TransactionBehavior, params};

fn stock(conn: &Connection, product: &str) -> i64 {
    conn.query_row("SELECT stock FROM products WHERE id=?1", [product], |r| {
        r.get(0)
    })
    .unwrap()
}

fn confirm_doc(
    conn: &mut Connection,
    table: &str,
    doc_id: &str,
    direction: i64,
    key: &str,
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let (status, product_id, qty): (String, String, i64) = tx
        .query_row(
            &format!("SELECT status, product_id, quantity FROM {table} WHERE id=?1"),
            [doc_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| e.to_string())?;
    if status != "draft" {
        return Err("already posted".into());
    }
    tx.execute(
        "INSERT INTO movements(id, product_id, delta, reason) VALUES(?1, ?2, ?3, ?4)",
        params![
            key,
            product_id,
            direction * qty,
            format!("{table}:{doc_id}")
        ],
    )
    .map_err(|e| format!("duplicate or invalid movement: {e}"))?;
    let updated = tx
        .execute(
            "UPDATE products SET stock = stock + ?1 WHERE id=?2 AND stock + ?1 >= 0",
            params![direction * qty, product_id],
        )
        .map_err(|e| e.to_string())?;
    if updated == 0 {
        return Err("insufficient stock".into());
    }
    tx.execute(
        &format!("UPDATE {table} SET status='confirmed' WHERE id=?1"),
        [doc_id],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn reverse_sales(conn: &mut Connection, doc_id: &str, rev_key: &str) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let (status, product_id, qty): (String, String, i64) = tx
        .query_row(
            "SELECT status, product_id, quantity FROM sales_orders WHERE id=?1",
            [doc_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| e.to_string())?;
    if status != "confirmed" {
        return Err("only confirmed sales order can be reversed".into());
    }
    tx.execute(
        "INSERT INTO movements(id, product_id, delta, reason) VALUES(?1, ?2, ?3, ?4)",
        params![
            rev_key,
            product_id,
            qty,
            format!("reversal:sales_orders:{doc_id}")
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE products SET stock = stock + ?1 WHERE id=?2",
        params![qty, product_id],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE sales_orders SET status='reversed' WHERE id=?1",
        [doc_id],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

#[test]
fn erp_atomic_flow_and_rollback() {
    let spec = parse(include_str!("../examples/erp.json")).unwrap();
    assert_eq!(spec["project"], "erp-app");

    let mut conn = Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn.execute_batch(
        "CREATE TABLE products(id TEXT PRIMARY KEY, stock INTEGER NOT NULL CHECK(stock >= 0)) STRICT;
         CREATE TABLE purchase_orders(id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES products(id), quantity INTEGER NOT NULL CHECK(quantity > 0), status TEXT NOT NULL) STRICT;
         CREATE TABLE sales_orders(id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES products(id), quantity INTEGER NOT NULL CHECK(quantity > 0), status TEXT NOT NULL) STRICT;
         CREATE TABLE movements(id TEXT PRIMARY KEY, product_id TEXT NOT NULL REFERENCES products(id), delta INTEGER NOT NULL, reason TEXT NOT NULL) STRICT;",
    )
    .unwrap();
    conn.execute("INSERT INTO products VALUES('p1', 0)", [])
        .unwrap();
    conn.execute(
        "INSERT INTO purchase_orders VALUES('po1', 'p1', 10, 'draft')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sales_orders VALUES('so1', 'p1', 4, 'draft')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sales_orders VALUES('so2', 'p1', 11, 'draft')",
        [],
    )
    .unwrap();

    // Draft does not affect stock
    assert_eq!(stock(&conn, "p1"), 0);

    // Receive 10 -> stock 10; retry blocked
    confirm_doc(&mut conn, "purchase_orders", "po1", 1, "m-po1").unwrap();
    assert_eq!(stock(&conn, "p1"), 10);
    assert!(confirm_doc(&mut conn, "purchase_orders", "po1", 1, "m-po1-dup").is_err());

    // Insufficient stock rolls back entire sales order (remains draft, stock stays 10)
    assert!(confirm_doc(&mut conn, "sales_orders", "so2", -1, "m-so2").is_err());
    assert_eq!(stock(&conn, "p1"), 10);
    let so2_status: String = conn
        .query_row("SELECT status FROM sales_orders WHERE id='so2'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(so2_status, "draft");

    // Ship 4 -> stock 6; reverse ship -> stock 10 with 3 traceable movement rows
    confirm_doc(&mut conn, "sales_orders", "so1", -1, "m-so1").unwrap();
    assert_eq!(stock(&conn, "p1"), 6);
    reverse_sales(&mut conn, "so1", "m-so1-rev").unwrap();
    assert_eq!(stock(&conn, "p1"), 10);
    let trail: i64 = conn
        .query_row("SELECT count(*) FROM movements", [], |r| r.get(0))
        .unwrap();
    assert_eq!(trail, 3);
}
