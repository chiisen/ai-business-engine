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
