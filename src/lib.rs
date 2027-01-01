mod rules;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

pub const SCHEMA: &str = include_str!("../schema.json");
static VALIDATOR: LazyLock<jsonschema::Validator> = LazyLock::new(|| {
    jsonschema::options()
        .should_validate_formats(true)
        .build(&serde_json::from_str(SCHEMA).unwrap())
        .unwrap()
});

pub fn parse(input: &str) -> Result<Value, String> {
    let spec = serde_json::from_str(input).map_err(|e| format!("$: {e}"))?;
    validate(&spec)?;
    Ok(spec)
}

// Below this boundary the schema guarantees all required keys and value types.
fn items(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}
fn string(v: &Value) -> &str {
    v.as_str().unwrap()
}

pub fn validate(s: &Value) -> Result<(), String> {
    VALIDATOR
        .validate(s)
        .map_err(|e| format!("{}: {e}", e.instance_path()))?;
    let mut ids = HashSet::new();
    for kind in ["entities", "payments", "reports", "pages"] {
        for (i, b) in items(&s[kind]).iter().enumerate() {
            if !ids.insert(string(&b["id"])) {
                return Err(format!("/{kind}/{i}/id: duplicate ID"));
            }
        }
    }
    let mut entities = HashMap::new();
    let mut reads = HashSet::new();
    for (i, e) in items(&s["entities"]).iter().enumerate() {
        let id = string(&e["id"]);
        for field in ["id", "tenant_id", "owner_id"] {
            if e["fields"][field] != "uuid" {
                return Err(format!("/entities/{i}/fields/{field}: expected uuid"));
            }
        }
        if let Some(state) = e.get("state") {
            if !items(&s["payments"]).is_empty() {
                return Err(format!("/entities/{i}/state: requires entity CRUD"));
            }
            if e["fields"][string(&state["field"])] != "string" {
                return Err(format!("/entities/{i}/state/field: expected string field"));
            }
        }
        if let Some(req) = e.get("required").and_then(Value::as_array) {
            for (j, field) in req.iter().enumerate() {
                if e["fields"].get(string(field)).is_none() {
                    return Err(format!("/entities/{i}/required/{j}: unknown field"));
                }
            }
        }
        if let Some(uniq) = e.get("unique").and_then(Value::as_array) {
            for (j, item) in uniq.iter().enumerate() {
                match item {
                    Value::String(field) if e["fields"].get(field.as_str()).is_none() => {
                        return Err(format!("/entities/{i}/unique/{j}: unknown field"));
                    }
                    Value::String(_) => {}
                    Value::Array(cols) => {
                        for (k, col) in cols.iter().enumerate() {
                            if e["fields"].get(string(col)).is_none() {
                                return Err(format!("/entities/{i}/unique/{j}/{k}: unknown field"));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        entities.insert(id, &e["fields"]);
        reads.insert(format!("{id}.list"));
    }
    for (i, e) in items(&s["entities"]).iter().enumerate() {
        if let Some(refs) = e.get("references").and_then(Value::as_object) {
            for (field, target) in refs {
                let Some(src_ty) = e["fields"].get(field.as_str()) else {
                    return Err(format!("/entities/{i}/references/{field}: unknown field"));
                };
                let spec = string(target);
                let (target_entity, target_field) = spec.split_once('.').unwrap_or((spec, "id"));
                let Some(target_fields) = entities.get(target_entity) else {
                    return Err(format!("/entities/{i}/references/{field}: unknown entity"));
                };
                let Some(dst_ty) = target_fields.get(target_field) else {
                    return Err(format!(
                        "/entities/{i}/references/{field}: unknown target field"
                    ));
                };
                if src_ty != dst_ty {
                    return Err(format!(
                        "/entities/{i}/references/{field}: type mismatch ({src_ty} vs {dst_ty})"
                    ));
                }
                if target_field != "id" {
                    let target_node = items(&s["entities"])
                        .iter()
                        .find(|n| n["id"] == target_entity)
                        .unwrap();
                    let is_unique = target_node
                        .get("unique")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| arr.iter().any(|u| u == target_field));
                    if !is_unique {
                        return Err(format!(
                            "/entities/{i}/references/{field}: target field {target_entity}.{target_field} must be unique"
                        ));
                    }
                }
            }
        }
    }
    if !items(&s["payments"]).is_empty() && s.get("seed").is_none() {
        return Err("/seed: required when payments are configured".into());
    }
    rules::validate(s)?;
    let mut actions = HashSet::new();
    for id in entities.keys() {
        for verb in ["create", "update", "delete"] {
            actions.insert(format!("{id}.{verb}"));
        }
    }
    let mut ledgers = HashSet::new();
    for (i, p) in items(&s["payments"]).iter().enumerate() {
        let id = string(&p["id"]);
        let entity = string(&p["entity"]);
        let fields = entities
            .get(entity)
            .ok_or_else(|| format!("/payments/{i}/entity: unknown entity"))?;
        let field = string(&p["amount_field"]);
        if fields.get(field).is_none() {
            return Err(format!("/payments/{i}/amount_field: unknown field"));
        }
        if fields[field] != "money" {
            let index = items(&s["entities"])
                .iter()
                .position(|e| e["id"] == entity)
                .unwrap();
            return Err(format!("/entities/{index}/fields/{field}: expected money"));
        }
        ledgers.insert(format!("{id}.ledger"));
        actions.extend([
            format!("{id}.simulate"),
            format!("{id}.refund_mock"),
            format!("{id}.request_refund"),
            format!("{id}.review"),
        ]);
    }
    let mut metrics = HashMap::new();
    let entity_mode = items(&s["payments"]).is_empty();
    for (i, r) in items(&s["reports"]).iter().enumerate() {
        if entity_mode {
            let fields = string(&r["source"])
                .strip_suffix(".list")
                .and_then(|name| entities.get(name))
                .ok_or_else(|| format!("/reports/{i}/source: unknown entity list"))?;
            if !matches!(
                fields[string(&r["group_by"])].as_str(),
                Some("string" | "uuid")
            ) {
                return Err(format!(
                    "/reports/{i}/group_by: expected string or uuid field"
                ));
            }
            if items(&r["metrics"]) != ["count"] {
                return Err(format!("/reports/{i}/metrics: expected count"));
            }
            if r.get("export").is_some() {
                return Err(format!("/reports/{i}/export: not supported"));
            }
            let filter = r
                .get("filter")
                .ok_or_else(|| format!("/reports/{i}/filter: required"))?;
            let expected = if let Some(limit) = filter.get("lte_field") {
                if fields[string(limit)] != "integer" {
                    return Err(format!(
                        "/reports/{i}/filter/lte_field: expected integer field"
                    ));
                }
                "integer"
            } else {
                "datetime"
            };
            if fields[string(&filter["field"])] != expected {
                return Err(format!(
                    "/reports/{i}/filter/field: expected {expected} field"
                ));
            }
        } else {
            if !ledgers.contains(string(&r["source"])) {
                return Err(format!("/reports/{i}/source: unknown ledger"));
            }
            if r["group_by"] != "local_day" || r.get("filter").is_some() {
                return Err(format!(
                    "/reports/{i}/group_by: expected unfiltered local_day"
                ));
            }
            if items(&r["metrics"]).iter().any(|metric| metric == "count") {
                return Err(format!("/reports/{i}/metrics: unknown ledger metric"));
            }
        }
        let id = string(&r["id"]);
        let perm = format!("{id}.read");
        if r["permission"] != perm {
            return Err(format!("/reports/{i}/permission: expected {perm}"));
        }
        for m in items(&r["metrics"]) {
            metrics.insert(format!("{id}.{}", string(m)), perm.clone());
        }
        if r["export"].as_array().is_some_and(|a| !a.is_empty()) {
            actions.insert(format!("{id}.export"));
        }
        reads.insert(perm);
    }
    let mut granted = HashSet::new();
    for (role, r) in s["roles"].as_object().unwrap() {
        for (i, a) in items(&r["allow"]).iter().enumerate() {
            let a = string(a);
            if !reads.contains(a) && !actions.contains(a) {
                return Err(format!("/roles/{role}/allow/{i}: unknown operation"));
            }
            granted.insert(a);
        }
    }
    for (i, a) in items(&s["runtime_mcp"]["allow"]).iter().enumerate() {
        if !reads.contains(string(a)) || !granted.contains(string(a)) {
            return Err(format!(
                "/runtime_mcp/allow/{i}: expected a granted read operation"
            ));
        }
    }
    for (i, p) in items(&s["pages"]).iter().enumerate() {
        let blocks = items(&p["blocks"]);
        let mut filters = HashSet::new();
        for (j, b) in blocks.iter().enumerate() {
            if let Some(id) = b["id"].as_str()
                && (!filters.insert(id) || ids.contains(id))
            {
                return Err(format!("/pages/{i}/blocks/{j}/id: duplicate ID"));
            }
        }
        for (j, b) in blocks.iter().enumerate() {
            let at = format!("/pages/{i}/blocks/{j}");
            let expected = match string(&b["type"]) {
                "date_range" => continue,
                "data_table" => {
                    let source = string(&b["source"]);
                    if !source.ends_with(".list") || !reads.contains(source) {
                        return Err(format!("{at}/source: unknown list"));
                    }
                    source
                }
                _ => {
                    if entity_mode && (b["type"] != "stat_card" || b.get("filter").is_some()) {
                        return Err(format!(
                            "{at}: expected entity stat_card with report filter"
                        ));
                    }
                    if !entity_mode && !b["filter"].as_str().is_some_and(|id| filters.contains(id))
                    {
                        return Err(format!("{at}/filter: unknown date range"));
                    }
                    metrics
                        .get(string(&b["bind"]))
                        .ok_or_else(|| format!("{at}/bind: unknown report metric"))?
                }
            };
            if b["permission"] != expected || !granted.contains(expected) {
                return Err(format!(
                    "{at}/permission: requires a role granting {expected}"
                ));
            }
        }
    }
    Ok(())
}
