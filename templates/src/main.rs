use payment_demo::{
    api::{App, Identity, router},
    open,
};
use std::sync::{Arc, Mutex};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let id = "00000000-0000-0000-0000-000000000001";
    let db = open(":memory:")?;
    db.execute("INSERT INTO tenants VALUES(?)", [id])?;
    let app = App {
        db: Arc::new(Mutex::new(db)),
        identity: Some(Identity {
            role: "manager".into(),
            tenant: id.into(),
            user: id.into(),
        }),
    };
    let routes = router(app)
        .route(
            "/",
            axum::routing::get(|| async {
                axum::response::Html(include_str!("../web/dist/index.html"))
            }),
        )
        .route(
            "/app.js",
            axum::routing::get(|| async {
                (
                    [("content-type", "text/javascript")],
                    include_str!("../web/dist/app.js"),
                )
            }),
        )
        .route(
            "/app.css",
            axum::routing::get(|| async {
                (
                    [("content-type", "text/css")],
                    include_str!("../web/dist/app.css"),
                )
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    eprintln!("http://{}", listener.local_addr()?);
    axum::serve(listener, routes).await?;
    Ok(())
}
