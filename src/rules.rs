use super::{items, string};
use serde_json::Value;

use std::collections::HashSet;

// 0.1 字串規則和未覆寫的角色都沿用原名。
fn entity_name<'a>(rule: &'a Value, role: &'a str) -> &'a str {
    rule["entities"][role]["id"].as_str().unwrap_or(role)
}

pub fn validate(spec: &Value) -> Result<(), String> {
    let Some(rules) = spec["rules"].as_array() else {
        return Ok(());
    };
    if !items(&spec["payments"]).is_empty() {
        return Err("/rules: only available in entity applications".into());
    }
    let entities = items(&spec["entities"]);
    let mut kinds = HashSet::new();
    for (i, rule) in rules.iter().enumerate() {
        let name = rule.as_str().unwrap_or_else(|| string(&rule["kind"]));
        if !kinds.insert(name) {
            return Err(format!("/rules/{i}: duplicate rule"));
        }
        let required: &[(&str, &[(&str, &str)])] = match name {
            "contact_privacy" => &[("customers", &[("email", "string"), ("phone", "string")])],
            "staff_directory" => &[
                ("departments", &[]),
                (
                    "employees",
                    &[
                        ("department_id", "departments.id"),
                        ("status", "string"),
                        ("title", "string"),
                        ("left_at", "datetime"),
                    ],
                ),
            ],
            "stock_movements" => &[
                (
                    "products",
                    &[("stock", "integer"), ("low_stock_threshold", "integer")],
                ),
                (
                    "stock_movements",
                    &[
                        ("product_id", "products.id"),
                        ("request_key", "string"),
                        ("direction", "string"),
                        ("quantity", "integer"),
                    ],
                ),
            ],
            "booking_slots" => &[
                ("resources", &[("duration_minutes", "integer")]),
                (
                    "bookings",
                    &[
                        ("resource_id", "resources.id"),
                        ("start_at", "datetime"),
                        ("end_at", "datetime"),
                        ("status", "string"),
                    ],
                ),
            ],
            "sales_posting" => &[
                ("products", &[("stock", "integer")]),
                (
                    "purchase_orders",
                    &[
                        ("product_id", "products.id"),
                        ("status", "string"),
                        ("quantity", "integer"),
                        ("request_key", "string"),
                    ],
                ),
                (
                    "sales_orders",
                    &[
                        ("product_id", "products.id"),
                        ("status", "string"),
                        ("quantity", "integer"),
                        ("request_key", "string"),
                    ],
                ),
            ],
            _ => return Err(format!("/rules/{i}: unregistered rule")),
        };
        let path = format!("/rules/{i}/entities");
        if let Some(bindings) = rule["entities"].as_object() {
            for key in bindings.keys() {
                if !required.iter().any(|(role, _)| role == key) {
                    return Err(format!("{path}/{key}: unknown entity role"));
                }
            }
        }
        let mut tables = HashSet::new();
        for &(role, fields) in required {
            let table = entity_name(rule, role);
            let binding = format!("{path}/{role}");
            if !tables.insert(table) {
                return Err(format!("{binding}/id: duplicate entity"));
            }
            let (index, entity) = entities
                .iter()
                .enumerate()
                .find(|(_, e)| e["id"] == table)
                .ok_or_else(|| format!("{binding}/id: missing {table}"))?;
            let mapping = &rule["entities"][role]["fields"];
            if let Some(overrides) = mapping.as_object() {
                for key in overrides.keys() {
                    if !fields.iter().any(|(slot, _)| slot == key) {
                        return Err(format!("{binding}/fields/{key}: unknown field role"));
                    }
                }
            }
            let mut columns = HashSet::from(["id", "tenant_id", "owner_id"]);
            for &(slot, kind) in fields {
                let field = mapping[slot].as_str().unwrap_or(slot);
                if !columns.insert(field) {
                    return Err(format!(
                        "{binding}/fields/{slot}: duplicate or reserved field"
                    ));
                }
                let path = format!("/entities/{index}");
                if let Some(target) = kind.strip_suffix(".id") {
                    let target = entity_name(rule, target);
                    let expected = format!("{target}.id");
                    let reference = entity["references"][field].as_str();
                    if reference != Some(target) && reference != Some(expected.as_str()) {
                        return Err(format!("{path}/references/{field}: expected {expected}"));
                    }
                } else if entity["fields"][field] != kind {
                    return Err(format!("{path}/fields/{field}: expected {kind}"));
                }
                if !matches!(slot, "phone" | "left_at")
                    && entity["required"]
                        .as_array()
                        .is_some_and(|list| !list.iter().any(|v| v == field))
                {
                    return Err(format!("{path}/required: missing {field}"));
                }
                // 字串版遮罩原本不要求唯一鍵，保留舊規格的可讀性。
                if (slot == "request_key" || (slot == "email" && rule.is_object()))
                    && !entity["unique"].as_array().is_some_and(|list| {
                        list.iter().any(|v| {
                            v == field
                                || v.as_array()
                                    .is_some_and(|cols| cols.len() == 1 && cols[0] == field)
                        })
                    })
                {
                    return Err(format!("{path}/unique: missing {field}"));
                }
            }
        }
        // 部門與遮罩欄位不可經未套用相同限制的通用報表繞道讀取。
        if matches!(name, "staff_directory" | "contact_privacy") {
            for (j, report) in items(&spec["reports"]).iter().enumerate() {
                if string(&report["source"])
                    .strip_suffix(".list")
                    .is_some_and(|table| tables.contains(table))
                {
                    return Err(format!("/reports/{j}/source: restricted directory"));
                }
            }
        }
    }
    Ok(())
}
