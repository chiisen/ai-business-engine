use super::{items, string};
use serde_json::Value;

// 規則依賴固定的欄位與關聯。先在規格邊界拒絕缺漏，避免匯出後才出現 SQL 錯誤。
pub fn validate(spec: &Value) -> Result<(), String> {
    let Some(rules) = spec["rules"].as_array() else {
        return Ok(());
    };
    if !items(&spec["payments"]).is_empty() {
        return Err("/rules: only available in entity applications".into());
    }
    let entities = items(&spec["entities"]);
    for (i, rule) in rules.iter().enumerate() {
        let required: &[(&str, &[(&str, &str)])] = match string(rule) {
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
        for &(table, fields) in required {
            let (index, entity) = entities
                .iter()
                .enumerate()
                .find(|(_, e)| e["id"] == table)
                .ok_or_else(|| format!("/rules/{i}: missing {table}"))?;
            for &(field, kind) in fields {
                let path = format!("/entities/{index}");
                if kind.ends_with(".id") {
                    if entity["references"][field] != kind {
                        return Err(format!("{path}/references/{field}: expected {kind}"));
                    }
                } else if entity["fields"][field] != kind {
                    return Err(format!("{path}/fields/{field}: expected {kind}"));
                }
                if !matches!(field, "phone" | "left_at")
                    && entity["required"]
                        .as_array()
                        .is_some_and(|list| !list.iter().any(|v| v == field))
                {
                    return Err(format!("{path}/required: missing {field}"));
                }
                if field == "request_key"
                    && !entity["unique"]
                        .as_array()
                        .is_some_and(|list| list.iter().any(|v| v == field))
                {
                    return Err(format!("{path}/unique: missing request_key"));
                }
            }
        }
        // 部門與遮罩欄位不可經未套用相同限制的通用報表繞道讀取。
        for (j, report) in items(&spec["reports"]).iter().enumerate() {
            let source = string(&report["source"]);
            if matches!(
                (string(rule), source),
                ("staff_directory", "departments.list" | "employees.list")
                    | ("contact_privacy", "customers.list")
            ) {
                return Err(format!("/reports/{j}/source: restricted directory"));
            }
        }
    }
    Ok(())
}
