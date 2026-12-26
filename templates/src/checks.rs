use super::api::*;
use axum::{body::Body, http::Request};
use tower::ServiceExt;
pub const ID: &str = "00000000-0000-0000-0000-000000000001";
fn app(role: &str) -> App {
    let db = super::open(":memory:").unwrap();
    db.execute("INSERT INTO tenants VALUES(?)", [ID]).unwrap();
    App {
        db: std::sync::Arc::new(std::sync::Mutex::new(db)),
        identity: Some(Identity {
            role: role.into(),
            tenant: ID.into(),
            user: ID.into(),
        }),
    }
}
async fn send(app: &App, method: &str, path: &str, data: &str) -> u16 {
    let req = Request::builder()
        .uri(path)
        .method(method)
        .header("content-type", "application/json")
        .body(Body::from(data.to_string()))
        .unwrap();
    router(app.clone())
        .oneshot(req)
        .await
        .unwrap()
        .status()
        .as_u16()
}
#[tokio::test]
async fn routes() {
    let mut a = app("manager");
    if !a.identity.as_ref().unwrap().allows("orders.list") {
        return;
    }
    assert_eq!(send(&a, "GET", "/orders?page=0", "").await, 400);
    assert_eq!(send(&a, "GET", "/orders?page=1&q=%27", "").await, 200);
    let path = format!("/orders/{ID}");
    let valid = r#"{"amount":1200}"#;
    if ["create", "update", "delete"]
        .iter()
        .all(|op| a.identity.as_ref().unwrap().allows(&format!("orders.{op}")))
    {
        assert_eq!(send(&a, "POST", &path, r#"{"amount":-1}"#).await, 400);
        assert_eq!(send(&a, "POST", &path, valid).await, 200);
        assert_eq!(
            list_orders(&a, Filter::default()).unwrap().0["orders"][0]["amount"],
            1200
        );
        assert_eq!(send(&a, "PUT", &path, r#"{"amount":300}"#).await, 200);
        assert_eq!(
            list_orders(&a, Filter::default()).unwrap().0["orders"][0]["amount"],
            300
        );
        assert_eq!(send(&a, "DELETE", &path, "").await, 200);
        assert_eq!(
            list_orders(&a, Filter::default()).unwrap().0["orders"],
            serde_json::json!([])
        );
        a.identity = None;
        assert_eq!(send(&a, "POST", &path, valid).await, 403);
    } else if !SPEC["roles"].as_object().unwrap().values().any(|r| {
        r["allow"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "orders.create")
    }) {
        assert_ne!(send(&a, "POST", &path, valid).await, 200);
    }
    a.identity = None;
    assert_eq!(send(&a, "GET", "/orders", "").await, 403);
}
