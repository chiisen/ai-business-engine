use business_engine::parse;
use serde_json::{Value, json};
const SAMPLE: &str = include_str!("../examples/payment-demo.json");
#[test]
fn demo() {
    let spec = parse(SAMPLE).unwrap();
    assert_eq!(spec["spec_version"], "0.1");
    assert_eq!(spec["entities"][0]["id"], "orders");
}
#[test]
fn rejects_invalid_specs_at_source() {
    for (path, bad) in [
        ("/spec_version", json!("2")),
        ("/payments/0/provider", json!("live")),
        ("/payments/0/id", json!("orders")),
        ("/entities/0/fields/amount", json!("float")),
        ("/entities/0/fields/amount", json!("string")),
        ("/payments/0/entity", json!("missing")),
        ("/reports/0/source", json!("orders.ledger")),
        ("/roles/manager/allow/0", json!("orders.admin")),
        ("/runtime_mcp/allow/0", json!("checkout.simulate")),
        ("/pages/0/blocks/1/filter", json!("other")),
        ("/pages/0/blocks/3/permission", json!("revenue.read")),
        ("/pages/0/blocks/1/bind", json!("revenue.total")),
        ("/seed/as_of", json!("2026-02-30")),
    ] {
        let mut v: Value = serde_json::from_str(SAMPLE).unwrap();
        *v.pointer_mut(path).unwrap() = bad;
        let err = parse(&v.to_string()).unwrap_err();
        assert!(
            err.starts_with(path) && err.len() > path.len() + 2,
            "{path}: {err}"
        );
    }
}

#[test]
fn entity_only_spec_validation() {
    let base = json!({
        "spec_version": "0.1",
        "project": "catalog-app",
        "mode": "demo",
        "database": { "driver": "sqlite" },
        "timezone": "Asia/Taipei",
        "currency": "TWD",
        "money_scale": 0,
        "entities": [
            {
                "id": "products",
                "fields": {
                    "id": "uuid",
                    "tenant_id": "uuid",
                    "owner_id": "uuid",
                    "sku": "string",
                    "name": "string",
                    "price": "money",
                    "stock": "integer",
                    "active": "boolean"
                },
                "required": ["sku", "name", "price"],
                "unique": ["sku"]
            },
            {
                "id": "customers",
                "fields": {
                    "id": "uuid",
                    "tenant_id": "uuid",
                    "owner_id": "uuid",
                    "email": "string",
                    "name": "string",
                    "lead_product_id": "uuid"
                },
                "required": ["email", "name"],
                "unique": ["email"],
                "references": { "lead_product_id": "products.id" }
            }
        ],
        "payments": [],
        "roles": {
            "staff": {
                "scope": "owned",
                "allow": ["products.list", "customers.list"]
            },
            "admin": {
                "scope": "tenant",
                "allow": [
                    "products.list", "products.create", "products.update", "products.delete",
                    "customers.list", "customers.create", "customers.update", "customers.delete"
                ]
            }
        },
        "reports": [],
        "pages": [
            {
                "id": "catalog",
                "title": "商品與客戶",
                "blocks": [
                    { "type": "data_table", "source": "products.list", "permission": "products.list" },
                    { "type": "data_table", "source": "customers.list", "permission": "customers.list" }
                ]
            }
        ],
        "runtime_mcp": { "allow": ["products.list", "customers.list"] }
    });
    assert!(parse(&base.to_string()).is_ok());

    for (expected_prefix, mutate) in [
        (
            "/entities/0/required/0",
            Box::new(|v: &mut Value| v["entities"][0]["required"] = json!(["missing"]))
                as Box<dyn Fn(&mut Value)>,
        ),
        (
            "/entities/0/unique/0",
            Box::new(|v: &mut Value| v["entities"][0]["unique"] = json!(["missing"])),
        ),
        (
            "/entities/1/references/lead_product_id",
            Box::new(|v: &mut Value| {
                v["entities"][1]["references"]["lead_product_id"] = json!("unknown.id")
            }),
        ),
        (
            "/entities/1/references/lead_product_id",
            Box::new(|v: &mut Value| {
                v["entities"][1]["references"]["lead_product_id"] = json!("products.sku")
            }),
        ),
        (
            "/entities/1/references/lead_product_id",
            Box::new(|v: &mut Value| {
                v["entities"][1]["references"]["lead_product_id"] = json!("products.name")
            }),
        ),
    ] {
        let mut bad = base.clone();
        mutate(&mut bad);
        let err = parse(&bad.to_string()).unwrap_err();
        assert!(err.starts_with(expected_prefix), "{expected_prefix}: {err}");
    }

    let mut no_seed = serde_json::from_str::<Value>(SAMPLE).unwrap();
    no_seed.as_object_mut().unwrap().remove("seed");
    assert!(
        parse(&no_seed.to_string())
            .unwrap_err()
            .starts_with("/seed")
    );
}
