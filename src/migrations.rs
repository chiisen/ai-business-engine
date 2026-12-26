use super::{Files, Result};
use serde_json::Value;

fn column(name: &str, ty: &Value, required: bool) -> Result<String> {
    let n = format!("\"{name}\"");
    let def = match ty.as_str().unwrap() {
        "uuid" => format!(
            "TEXT CHECK(length({n})=36 AND substr({n},9,1)='-' AND substr({n},14,1)='-' AND substr({n},19,1)='-' AND substr({n},24,1)='-' AND length(replace({n},'-',''))=32 AND replace({n},'-','') NOT GLOB '*[^a-f0-9]*')"
        ),
        "money" => format!("INTEGER CHECK({n}>=0)"),
        "boolean" => format!("INTEGER CHECK({n} IN (0,1))"),
        "datetime" => format!(
            "TEXT CHECK({n} IS NULL OR strftime('%Y-%m-%dT%H:%M:%SZ',{n},'+0 days') IS {n})"
        ),
        "order_status" => format!(
            "TEXT CHECK({n} IN ('pending','paid','failed','unknown','partially_refunded','refunded'))"
        ),
        "integer" => "INTEGER".into(),
        "string" => "TEXT".into(),
        _ => return Err("unsupported column".into()),
    };
    let constraint = if name == "id" {
        " PRIMARY KEY"
    } else if required {
        " NOT NULL"
    } else {
        ""
    };
    Ok(format!("{n} {def}{constraint}"))
}

fn fields(spec: &Value) -> Result<&Value> {
    let entities = spec["entities"].as_array().unwrap();
    if entities.len() != 1 || entities[0]["id"] != "orders" {
        return Err("SQLite demo requires a single orders entity".into());
    }
    let f = &entities[0]["fields"];
    for (k, v) in [
        ("amount", "money"),
        ("status", "order_status"),
        ("created_at", "datetime"),
    ] {
        if f[k] != v {
            return Err(format!("orders requires {k}: {v}").into());
        }
    }
    if f.get("currency").is_some() {
        return Err("currency is managed by the engine".into());
    }
    Ok(f)
}
pub fn generate(spec: &Value, old: &Files, files: &mut Files) -> Result<()> {
    let next = fields(spec)?;
    let previous: Option<Value> = old
        .get("project.json")
        .map(|s| serde_json::from_str(s))
        .transpose()?;
    let mut sql = String::new();
    let mut paths = Vec::new();
    for (name, content) in old {
        if name.starts_with("migrations/") {
            if name != &format!("migrations/{:05}.sql", paths.len() + 1) {
                return Err("invalid migration sequence".into());
            }
            paths.push(name.clone());
            files.insert(name.clone(), content.clone());
        }
    }
    if paths.is_empty() {
        let cols = next
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| column(k, v, true))
            .collect::<Result<Vec<_>>>()?;
        sql = format!(
            "CREATE TABLE tenants(id TEXT PRIMARY KEY) STRICT;\nCREATE TABLE orders(\n {},\n currency TEXT NOT NULL DEFAULT 'TWD' CHECK(currency='TWD'),\n FOREIGN KEY(tenant_id) REFERENCES tenants(id)\n) STRICT;\n",
            cols.join(",\n ")
        );
    } else {
        let before = fields(previous.as_ref().ok_or("missing previous spec")?)?;
        for (key, ty) in before.as_object().unwrap() {
            if next[key] != *ty {
                return Err(format!(
                    "destructive change to {key} requires manual review and backup"
                )
                .into());
            }
        }
        for (key, ty) in next.as_object().unwrap() {
            if before.get(key).is_none() {
                sql += &format!(
                    "ALTER TABLE orders ADD COLUMN {};\n",
                    column(key, ty, false)?
                );
            }
        }
    }
    if !paths
        .iter()
        .any(|p| files[p].contains("CREATE TABLE ledger("))
    {
        sql += include_str!("../templates/ledger.sql");
    }
    if !paths
        .iter()
        .any(|p| files[p].contains("CREATE TABLE attempts("))
    {
        sql += include_str!("../templates/attempts.sql");
    }
    if !paths
        .iter()
        .any(|p| files[p].contains("CREATE TABLE export_audit("))
    {
        sql += "CREATE TABLE export_audit(actor TEXT NOT NULL,tenant_id TEXT NOT NULL,report TEXT NOT NULL,format TEXT NOT NULL,rows INTEGER NOT NULL,created_at TEXT DEFAULT CURRENT_TIMESTAMP) STRICT;\n";
    }
    if !paths
        .iter()
        .any(|p| files[p].contains("CREATE TABLE refund_requests("))
    {
        sql += include_str!("../templates/requests.sql");
    }
    if !sql.is_empty() {
        let name = format!("migrations/{:05}.sql", paths.len() + 1);
        files.insert(name.clone(), sql);
        paths.push(name);
    }
    let imports = paths
        .iter()
        .map(|p| format!("include_str!(\"../{p}\")"))
        .collect::<Vec<_>>()
        .join(",\n");
    files.insert(
        "src/migrations.rs".into(),
        format!("pub const SQL: &[&str] = &[{imports}];\n"),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::json;
    #[test]
    fn upgrade() {
        let mut spec =
            business_engine::parse(include_str!("../examples/payment-demo.json")).unwrap();
        let mut old = Files::new();
        generate(&spec, &Files::new(), &mut old).unwrap();
        old.insert("project.json".into(), spec.to_string());
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("db");
        let db = Connection::open(&file).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        db.execute_batch(&old["migrations/00001.sql"]).unwrap();
        let id = "00000000-0000-0000-0000-000000000001";
        let time = "2026-12-26T00:00:00Z";
        let insert = || {
            db.execute("INSERT INTO orders(id,tenant_id,owner_id,amount,status,created_at) VALUES(?1,?1,?1,1200,'pending',?2)",[id,time])
        };
        assert!(insert().is_err());
        db.execute("INSERT INTO tenants VALUES(?)", [id]).unwrap();
        insert().unwrap();
        drop(db);
        spec["entities"][0]["fields"]["active"] = json!("boolean");
        let mut new = Files::new();
        generate(&spec, &old, &mut new).unwrap();
        assert_eq!(new["migrations/00001.sql"], old["migrations/00001.sql"]);
        let db = Connection::open(file).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        db.execute_batch(&new["migrations/00002.sql"]).unwrap();
        db.execute("UPDATE orders SET active=1", []).unwrap();
        let row: (String, i64, bool, String) = db
            .query_row("SELECT id,amount,active,created_at FROM orders", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap();
        assert_eq!(row, (id.into(), 1200, true, time.into()));
        for expr in [
            "id='bad'",
            "created_at='2026-02-30T00:00:00Z'",
            "amount=-1",
            "amount=1.5",
            "active=2",
        ] {
            assert!(
                db.execute(&format!("UPDATE orders SET {expr}"), [])
                    .is_err(),
                "{expr}"
            );
        }
        new.insert("project.json".into(), spec.to_string());
        spec["entities"][0]["fields"]
            .as_object_mut()
            .unwrap()
            .remove("active");
        assert!(generate(&spec, &new, &mut Files::new()).is_err());
    }
}
