use rusqlite::{Connection, params};
use serde_json::Value;
pub const TENANT: &str = "00000000-0000-0000-0000-000000000001";
pub fn seed(db: &mut Connection, seed: &Value) -> rusqlite::Result<i64> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS demo_seed(version INTEGER PRIMARY KEY) STRICT;")?;
    if tx.execute("INSERT OR IGNORE INTO demo_seed VALUES(1)", [])? == 1 {
        tx.execute("INSERT OR IGNORE INTO tenants VALUES(?)", [TENANT])?;
        let mut insert=tx.prepare("INSERT INTO orders(id,tenant_id,owner_id,amount,created_at,status) VALUES(?1,?2,?3,?4,strftime('%Y-%m-%dT04:00:00Z',?5,?6),'pending')")?;
        let mut state = seed["value"].as_u64().unwrap();
        let days = seed["days"].as_u64().unwrap();
        for i in 0..seed["orders"].as_u64().unwrap() {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let key = format!("10000000-0000-4000-8000-{i:012}");
            let owner = if i % 2 == 0 {
                TENANT
            } else {
                "00000000-0000-0000-0000-000000000002"
            };
            insert.execute(params![
                key,
                TENANT,
                owner,
                if i == 0 {
                    1200
                } else {
                    100 + (state % 10000) as i64
                },
                seed["as_of"].as_str().unwrap(),
                format!("-{} days", i % days)
            ])?;
        }
    }
    let count = tx.query_row("SELECT count(*) FROM orders", [], |r| r.get(0))?;
    tx.commit()?;
    Ok(count)
}
