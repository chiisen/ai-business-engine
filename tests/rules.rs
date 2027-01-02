use business_engine::{parse, validate};
use serde_json::{Value, json};

fn renamed(example: &str, replacements: &[(&str, &str)]) -> Value {
    let mut text = example.to_owned();
    for (old, new) in replacements {
        text = text
            .replace(&format!("\"{old}\""), &format!("\"{new}\""))
            .replace(&format!("\"{old}."), &format!("\"{new}."));
    }
    serde_json::from_str(&text).unwrap()
}

#[test]
fn legacy_string_rules_remain_valid() {
    for source in [
        include_str!("../examples/inventory.json"),
        include_str!("../examples/crm.json"),
        include_str!("../examples/hr.json"),
        include_str!("../examples/erp.json"),
        include_str!("../examples/booking.json"),
    ] {
        let spec = parse(source).unwrap();
        assert!(spec["rules"][0].is_string());
    }
}

#[test]
fn five_rules_accept_renamed_entities_and_fields() {
    let mapped_inventory = parse(include_str!("../examples/inventory_mapped.json")).unwrap();
    validate(&mapped_inventory).unwrap();

    let mut stock = renamed(
        include_str!("../examples/inventory.json"),
        &[
            ("products", "items"),
            ("stock_movements", "item_ledger"),
            ("stock", "on_hand"),
            ("low_stock_threshold", "reorder_level"),
            ("product_id", "item_id"),
            ("request_key", "idempotency_key"),
            ("direction", "flow"),
            ("quantity", "units"),
        ],
    );
    stock["rules"] = json!([{"kind":"stock_movements","entities":{
        "products":{"id":"items","fields":{"stock":"on_hand","low_stock_threshold":"reorder_level"}},
        "stock_movements":{"id":"item_ledger","fields":{
            "product_id":"item_id","request_key":"idempotency_key",
            "direction":"flow","quantity":"units"
        }}
    }}]);
    validate(&stock).unwrap();

    let mut booking = renamed(
        include_str!("../examples/booking.json"),
        &[
            ("resources", "rooms"),
            ("bookings", "reservations"),
            ("duration_minutes", "duration"),
            ("resource_id", "room_id"),
            ("start_at", "begins_at"),
            ("end_at", "ends_at"),
            ("status", "booking_state"),
        ],
    );
    booking["rules"] = json!([{"kind":"booking_slots","entities":{
        "resources":{"id":"rooms","fields":{"duration_minutes":"duration"}},
        "bookings":{"id":"reservations","fields":{
            "resource_id":"room_id","start_at":"begins_at",
            "end_at":"ends_at","status":"booking_state"
        }}
    }}]);
    validate(&booking).unwrap();

    let mut crm = renamed(
        include_str!("../examples/crm.json"),
        &[
            ("customers", "clients"),
            ("email", "contact_email"),
            ("phone", "contact_phone"),
        ],
    );
    crm["rules"] = json!([{"kind":"contact_privacy","entities":{
        "customers":{"id":"clients","fields":{
            "email":"contact_email","phone":"contact_phone"
        }}
    }}]);
    validate(&crm).unwrap();

    let mut hr = renamed(
        include_str!("../examples/hr.json"),
        &[
            ("departments", "teams"),
            ("employees", "staff"),
            ("department_id", "team_id"),
            ("status", "employment_state"),
            ("left_at", "departed_at"),
        ],
    );
    let index = hr["entities"]
        .as_array()
        .unwrap()
        .iter()
        .position(|entity| entity["id"] == "staff")
        .unwrap();
    let fields = hr["entities"][index]["fields"].as_object_mut().unwrap();
    let title = fields.remove("title").unwrap();
    fields.insert("job_title".to_owned(), title);
    for field in hr["entities"][index]["required"].as_array_mut().unwrap() {
        if field.as_str() == Some("title") {
            *field = json!("job_title");
        }
    }
    hr["rules"] = json!([{"kind":"staff_directory","entities":{
        "departments":{"id":"teams"},
        "employees":{"id":"staff","fields":{
            "department_id":"team_id","status":"employment_state",
            "title":"job_title","left_at":"departed_at"
        }}
    }}]);
    validate(&hr).unwrap();

    let mut erp = renamed(
        include_str!("../examples/erp.json"),
        &[
            ("products", "items"),
            ("purchase_orders", "purchase_docs"),
            ("sales_orders", "sale_docs"),
            ("stock", "on_hand"),
            ("product_id", "item_id"),
            ("status", "order_state"),
            ("quantity", "units"),
            ("request_key", "idempotency_key"),
        ],
    );
    erp["rules"] = json!([{"kind":"sales_posting","entities":{
        "products":{"id":"items","fields":{"stock":"on_hand"}},
        "purchase_orders":{"id":"purchase_docs","fields":{
            "product_id":"item_id","status":"order_state",
            "quantity":"units","request_key":"idempotency_key"
        }},
        "sales_orders":{"id":"sale_docs","fields":{
            "product_id":"item_id","status":"order_state",
            "quantity":"units","request_key":"idempotency_key"
        }}
    }}]);
    validate(&erp).unwrap();

    let mut crm_report = crm.clone();
    crm_report["reports"][0]["source"] = json!("clients.list");
    assert!(
        validate(&crm_report)
            .unwrap_err()
            .starts_with("/reports/0/source")
    );
    let mut hr_report = hr.clone();
    hr_report["reports"] = json!([{
        "id":"roster","source":"staff.list","group_by":"name",
        "metrics":["count"],"permission":"roster.read"
    }]);
    assert!(
        validate(&hr_report)
            .unwrap_err()
            .starts_with("/reports/0/source")
    );
}

#[test]
fn reject_invalid_rule_bindings_before_generation() {
    let mut spec: Value = serde_json::from_str(include_str!("../examples/inventory.json")).unwrap();
    spec["rules"] = json!([{"kind":"stock_movements","entities":{
        "products":{"id":"products","fields":{"stock":"stock"}},
        "stock_movements":{"id":"stock_movements","fields":{"request_key":"request_key"}}
    }}]);
    validate(&spec).unwrap();
    for (pointer, value, expected) in [
        (
            "/rules/0/entities/products/id",
            json!("missing"),
            "/rules/0/entities/products/id",
        ),
        (
            "/rules/0/entities/products/id",
            json!("products\"; DROP TABLE tenants; --"),
            "/rules/0",
        ),
        (
            "/rules/0/entities/products/fields/stock",
            json!("x+1"),
            "/rules/0",
        ),
        (
            "/rules/0/entities/products/fields/stock",
            json!("absent"),
            "/entities/0/fields/absent",
        ),
        (
            "/rules/0/entities/products/fields/stock",
            json!("sku"),
            "/entities/0/fields/sku",
        ),
        (
            "/rules/0/entities/products/fields/stock",
            json!("low_stock_threshold"),
            "/rules/0/entities/products/fields/",
        ),
        (
            "/rules/0/entities/products/fields",
            json!({"stcok":"stock"}),
            "/rules/0/entities/products/fields/stcok",
        ),
        (
            "/rules/0/entities/stock_movements/fields",
            json!({"product_id":"owner_id"}),
            "/rules/0/entities/stock_movements/fields/product_id",
        ),
        (
            "/rules/0/entities/stock_movements/id",
            json!("products"),
            "/rules/0/entities/stock_movements/id",
        ),
        (
            "/entities/1/references/product_id",
            json!("stock_movements.id"),
            "/entities/1/references/product_id",
        ),
        (
            "/entities/1/required",
            json!(["product_id", "direction", "quantity"]),
            "/entities/1/required",
        ),
        (
            "/entities/1/unique",
            json!([["request_key", "direction"]]),
            "/entities/1/unique",
        ),
        (
            "/rules",
            json!(["stock_movements", spec["rules"][0]]),
            "/rules/1",
        ),
    ] {
        let mut invalid = spec.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        let message = validate(&invalid).unwrap_err();
        assert!(message.starts_with(expected), "{pointer}: {message}");
    }
    let mut unknown_role = spec.clone();
    unknown_role["rules"][0]["entities"]["warehouse"] = json!({});
    assert!(
        validate(&unknown_role)
            .unwrap_err()
            .starts_with("/rules/0/entities/warehouse")
    );
}

#[test]
fn privacy_protects_mapped_source_and_requires_unique_email() {
    let mut spec: Value =
        serde_json::from_str(&include_str!("../examples/crm.json").replace("customers", "clients"))
            .unwrap();
    spec["rules"] = json!([{"kind":"contact_privacy","entities":{"customers":{"id":"clients"}}}]);
    validate(&spec).unwrap();
    spec["reports"][0]["source"] = json!("clients.list");
    assert!(
        validate(&spec)
            .unwrap_err()
            .starts_with("/reports/0/source")
    );
    spec["entities"][0]["unique"] = json!([]);
    assert!(
        validate(&spec)
            .unwrap_err()
            .starts_with("/entities/0/unique")
    );
}
