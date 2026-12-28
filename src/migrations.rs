use super::{Files, Result};
use serde_json::Value;

fn column(name: &str, ty: &Value, required: bool) -> Result<String> {
    let n = format!("\"{name}\"");
    let def = match ty.as_str().unwrap() {
        "uuid" => format!(
            "TEXT CHECK({n} IS NULL OR (length({n})=36 AND substr({n},9,1)='-' AND substr({n},14,1)='-' AND substr({n},19,1)='-' AND substr({n},24,1)='-' AND length(replace({n},'-',''))=32 AND replace({n},'-','') NOT GLOB '*[^a-f0-9]*'))"
        ),
        "money" => format!("INTEGER CHECK({n} IS NULL OR {n}>=0)"),
        "boolean" => format!("INTEGER CHECK({n} IS NULL OR {n} IN (0,1))"),
        "datetime" => format!(
            "TEXT CHECK({n} IS NULL OR strftime('%Y-%m-%dT%H:%M:%SZ',{n},'+0 days') IS {n})"
        ),
        "order_status" => format!(
            "TEXT CHECK({n} IS NULL OR {n} IN ('pending','paid','failed','unknown','partially_refunded','refunded'))"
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
fn is_required(entity: &Value, field: &str) -> bool {
    if matches!(field, "id" | "tenant_id" | "owner_id") {
        return true;
    }
    match entity.get("required").and_then(Value::as_array) {
        Some(list) => list.iter().any(|v| v.as_str() == Some(field)),
        None => true,
    }
}

fn create_entity_sql(entity: &Value) -> Result<String> {
    let id = entity["id"].as_str().unwrap();
    let fields = entity["fields"].as_object().unwrap();
    let mut parts = Vec::new();
    for (name, ty) in fields {
        parts.push(column(name, ty, is_required(entity, name))?);
    }
    parts.push("UNIQUE(\"tenant_id\",\"id\")".into());
    if let Some(uniques) = entity.get("unique").and_then(Value::as_array) {
        for item in uniques {
            let cols: Vec<String> = match item {
                Value::String(s) => vec![format!("\"{s}\"")],
                Value::Array(arr) => arr
                    .iter()
                    .map(|v| format!("\"{}\"", v.as_str().unwrap()))
                    .collect(),
                _ => continue,
            };
            parts.push(format!("UNIQUE(\"tenant_id\",{})", cols.join(",")));
        }
    }
    parts.push("FOREIGN KEY(\"tenant_id\") REFERENCES tenants(id)".into());
    if let Some(refs) = entity.get("references").and_then(Value::as_object) {
        for (field, target) in refs {
            let spec = target.as_str().unwrap();
            let (target_entity, target_field) = spec.split_once('.').unwrap_or((spec, "id"));
            parts.push(format!(
                "FOREIGN KEY(\"tenant_id\",\"{field}\") REFERENCES \"{target_entity}\"(\"tenant_id\",\"{target_field}\")"
            ));
        }
    }
    Ok(format!(
        "CREATE TABLE \"{id}\"(\n {}\n) STRICT;\n",
        parts.join(",\n ")
    ))
}

fn generate_entities(spec: &Value, old: &Files, files: &mut Files) -> Result<()> {
    let next_entities = spec["entities"].as_array().unwrap();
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
        sql.push_str("CREATE TABLE tenants(id TEXT PRIMARY KEY) STRICT;\n");
        for entity in next_entities {
            sql.push_str(&create_entity_sql(entity)?);
        }
    } else {
        let prev_spec = previous.as_ref().ok_or("missing previous spec")?;
        let prev_entities = prev_spec["entities"].as_array().unwrap();
        for before in prev_entities {
            let id = before["id"].as_str().unwrap();
            let after = next_entities
                .iter()
                .find(|e| e["id"].as_str() == Some(id))
                .ok_or_else(|| {
                    format!("destructive change removing entity {id} requires manual review")
                })?;
            let before_fields = before["fields"].as_object().unwrap();
            let after_fields = after["fields"].as_object().unwrap();
            for (k, ty) in before_fields {
                if after_fields.get(k) != Some(ty) {
                    return Err(format!(
                        "destructive change to {id}.{k} requires manual review and backup"
                    )
                    .into());
                }
            }
            if before.get("required") != after.get("required")
                || before.get("unique") != after.get("unique")
                || before.get("references") != after.get("references")
            {
                return Err(format!(
                    "destructive constraint change on {id} requires manual review and backup"
                )
                .into());
            }
            for (k, ty) in after_fields {
                if !before_fields.contains_key(k) {
                    if is_required(after, k) {
                        return Err(format!(
                            "adding required column {id}.{k} requires manual review"
                        )
                        .into());
                    }
                    sql.push_str(&format!(
                        "ALTER TABLE \"{id}\" ADD COLUMN {};\n",
                        column(k, ty, false)?
                    ));
                }
            }
        }
        for after in next_entities {
            let id = after["id"].as_str().unwrap();
            if !prev_entities.iter().any(|e| e["id"].as_str() == Some(id)) {
                sql.push_str(&create_entity_sql(after)?);
            }
        }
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

pub fn generate(spec: &Value, old: &Files, files: &mut Files) -> Result<()> {
    if spec["payments"].as_array().is_some_and(Vec::is_empty) {
        return generate_entities(spec, old, files);
    }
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
    // 維持第一版遷移內容，既有成品以 user_version 辨識是否還要補上通知欄位。
    if !paths
        .iter()
        .any(|p| files[p].contains("ALTER TABLE notifications ADD COLUMN outcome"))
    {
        let name = format!("migrations/{:05}.sql", paths.len() + 1);
        files.insert(
            name.clone(),
            include_str!("../templates/notification_events.sql").into(),
        );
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
        let notification_migration = old.remove("migrations/00002.sql").unwrap();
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
        db.execute(
            "INSERT INTO attempts VALUES(?1,'payment',?1,'captured',1200,'TWD','unknown')",
            [id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO notifications VALUES(?,'legacy','payment')",
            [id],
        )
        .unwrap();
        drop(db);
        spec["entities"][0]["fields"]["active"] = json!("boolean");
        let mut new = Files::new();
        generate(&spec, &old, &mut new).unwrap();
        assert_eq!(new["migrations/00001.sql"], old["migrations/00001.sql"]);
        assert_eq!(new["migrations/00003.sql"], notification_migration);
        let db = Connection::open(file).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        for path in ["migrations/00002.sql", "migrations/00003.sql"] {
            db.execute_batch(&new[path]).unwrap();
        }
        assert_eq!(
            db.query_row(
                "SELECT request_key,occurred_at,outcome FROM notifications WHERE event='legacy'",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                }
            )
            .unwrap(),
            ("payment".into(), None, None)
        );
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
        let mut regenerated = Files::new();
        generate(&spec, &new, &mut regenerated).unwrap();
        assert!(!regenerated.contains_key("migrations/00004.sql"));
        assert_eq!(regenerated["migrations/00003.sql"], notification_migration);
        spec["entities"][0]["fields"]
            .as_object_mut()
            .unwrap()
            .remove("active");
        assert!(generate(&spec, &new, &mut Files::new()).is_err());
    }
}
