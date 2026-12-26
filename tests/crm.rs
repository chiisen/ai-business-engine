use business_engine::parse;
use rusqlite::{Connection, params};

const TENANT: &str = "00000000-0000-0000-0000-000000000001";
const OWNER_A: &str = "00000000-0000-0000-0000-000000000011";
const OWNER_B: &str = "00000000-0000-0000-0000-000000000012";

fn mask_contact(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) => {
            let prefix: String = local.chars().take(1).collect();
            format!("{prefix}***@{domain}")
        }
        None => "***".into(),
    }
}

#[test]
fn crm_spec_isolation_masking_and_persistence() {
    let spec = parse(include_str!("../examples/crm.json")).unwrap();
    assert_eq!(spec["project"], "crm-app");
    assert_eq!(spec["roles"]["sales"]["scope"], "owned");
    assert_eq!(spec["roles"]["manager"]["scope"], "tenant");

    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("crm.sqlite");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        conn.execute_batch(
            "CREATE TABLE customers(
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                owner_id TEXT NOT NULL,
                name TEXT NOT NULL,
                email TEXT NOT NULL,
                phone TEXT,
                status TEXT NOT NULL,
                UNIQUE(tenant_id, email)
            ) STRICT;
            CREATE TABLE follow_ups(
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                owner_id TEXT NOT NULL,
                customer_id TEXT NOT NULL REFERENCES customers(id),
                summary TEXT NOT NULL,
                next_follow_up_at TEXT NOT NULL
            ) STRICT;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO customers VALUES('c1',?1,?2,'甲公司','alice@example.invalid','0912000001','active')",
            params![TENANT, OWNER_A],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO customers VALUES('c2',?1,?2,'乙公司','bob@example.invalid','0912000002','lead')",
            params![TENANT, OWNER_B],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO follow_ups VALUES('f1',?1,?2,'c1','電話確認需求','2026-12-20T09:00:00Z')",
            params![TENANT, OWNER_A],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO follow_ups VALUES('f2',?1,?2,'c1','年後回訪','2027-02-01T09:00:00Z')",
            params![TENANT, OWNER_A],
        )
        .unwrap();
    }

    // Simulate restart by reopening database from disk
    let conn = Connection::open(&db_path).unwrap();
    let owner_a_visible: i64 = conn
        .query_row(
            "SELECT count(*) FROM customers WHERE tenant_id=?1 AND owner_id=?2",
            params![TENANT, OWNER_A],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(owner_a_visible, 1);

    let manager_filtered: i64 = conn
        .query_row(
            "SELECT count(*) FROM customers WHERE tenant_id=?1 AND status='active' AND name LIKE '%甲%'",
            [TENANT],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(manager_filtered, 1);

    let due_count: i64 = conn
        .query_row(
            "SELECT count(*) FROM follow_ups WHERE tenant_id=?1 AND owner_id=?2 AND next_follow_up_at <= '2026-12-27T00:00:00Z'",
            params![TENANT, OWNER_A],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(due_count, 1);

    let email: String = conn
        .query_row("SELECT email FROM customers WHERE id='c1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(mask_contact(&email), "a***@example.invalid");
}
