use business_engine::parse;
use rusqlite::{Connection, params};

fn list_visible(
    conn: &Connection,
    role: &str,
    actor_id: &str,
    dept_id: &str,
) -> Result<Vec<(String, Option<String>)>, &'static str> {
    let mut out = Vec::new();
    match role {
        "employee" => {
            let mut stmt = conn
                .prepare("SELECT employee_code FROM employees WHERE id=?1 AND status='active'")
                .unwrap();
            for row in stmt
                .query_map([actor_id], |r| r.get::<_, String>(0))
                .unwrap()
            {
                out.push((row.unwrap(), None));
            }
        }
        "manager" => {
            let mut stmt = conn
                .prepare("SELECT employee_code, title FROM employees WHERE department_id=?1 AND status='active'")
                .unwrap();
            for row in stmt
                .query_map([dept_id], |r| {
                    Ok((r.get::<_, String>(0)?, Some(r.get::<_, String>(1)?)))
                })
                .unwrap()
            {
                out.push(row.unwrap());
            }
        }
        "hr" => {
            let mut stmt = conn
                .prepare("SELECT employee_code, left_at FROM employees")
                .unwrap();
            for row in stmt
                .query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .unwrap()
            {
                out.push(row.unwrap());
            }
        }
        _ => return Err("forbidden"),
    }
    Ok(out)
}

#[test]
fn hr_spec_history_and_role_permissions() {
    let spec = parse(include_str!("../examples/hr.json")).unwrap();
    assert_eq!(spec["project"], "hr-app");
    assert_eq!(spec["entities"][1]["unique"][0], "employee_code");

    let conn = Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn.execute_batch(
        "CREATE TABLE departments(id TEXT PRIMARY KEY, code TEXT NOT NULL UNIQUE, name TEXT NOT NULL) STRICT;
         CREATE TABLE employees(
             id TEXT PRIMARY KEY,
             department_id TEXT NOT NULL REFERENCES departments(id),
             employee_code TEXT NOT NULL UNIQUE,
             name TEXT NOT NULL,
             title TEXT NOT NULL,
             status TEXT NOT NULL CHECK(status IN ('active','terminated')),
             hired_at TEXT NOT NULL,
             left_at TEXT
         ) STRICT;",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO departments VALUES('d1','ENG','工程部'),('d2','FIN','財務部')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO employees VALUES('e1','d1','E001','林小明','工程師','active','2025-01-01T00:00:00Z',NULL)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO employees VALUES('e2','d2','E002','陳大華','專員','active','2025-02-01T00:00:00Z',NULL)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO employees VALUES('e3','d1','E003','王離職','資深工程師','terminated','2024-01-01T00:00:00Z','2026-06-30T00:00:00Z')",
        [],
    )
    .unwrap();

    // Duplicate employee_code rejected
    assert!(
        conn.execute(
            "INSERT INTO employees VALUES('e4','d1','E001','重複','實習生','active','2026-01-01T00:00:00Z',NULL)",
            params![]
        )
        .is_err()
    );

    // Employee sees only self without title/left_at fields
    assert_eq!(
        list_visible(&conn, "employee", "e1", "d1").unwrap(),
        vec![("E001".into(), None)]
    );
    // Manager sees only own active department (no cross-dept E002, no terminated E003)
    assert_eq!(
        list_visible(&conn, "manager", "e1", "d1").unwrap(),
        vec![("E001".into(), Some("工程師".into()))]
    );
    // HR retains terminated history with left_at
    let hr_rows = list_visible(&conn, "hr", "h1", "").unwrap();
    assert_eq!(hr_rows.len(), 3);
    assert!(
        hr_rows
            .iter()
            .any(|(c, left)| c == "E003" && left.is_some())
    );
    // Unknown role rejected
    assert!(list_visible(&conn, "guest", "e1", "d1").is_err());
}
