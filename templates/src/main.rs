mod runtime;
mod stdio;
use payment_demo::{
    api::{App, Identity, router},
    open,
};
use std::sync::{Arc, Mutex};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let id = "00000000-0000-0000-0000-000000000001";
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let mcp = match args.as_slice() {
        [] => false,
        [s] if s == "demo" => false,
        [s] if s == "mcp" => true,
        _ => return Err("unsupported mode".into()),
    };
    let role = match std::env::var("DEMO_ROLE") {
        Ok(role) if role == "sales" || role == "manager" => role,
        Err(std::env::VarError::NotPresent) if !mcp => "manager".into(),
        _ => return Err("set DEMO_ROLE to sales or manager".into()),
    };
    let dir = std::path::Path::new(".payment-demo");
    if !dir.exists() {
        std::fs::create_dir(dir)?;
    }
    if !dir.symlink_metadata()?.is_dir() {
        return Err("invalid demo directory".into());
    }
    let path = dir.join("demo.sqlite");
    if path.is_symlink() {
        return Err("invalid database path".into());
    }
    let db = open(path)?;
    db.execute("INSERT OR IGNORE INTO tenants VALUES(?)", [id])?;
    let app = App {
        db: Arc::new(Mutex::new(db)),
        identity: Some(Identity {
            role,
            tenant: id.into(),
            user: id.into(),
        }),
    };
    if mcp {
        return runtime::serve(&app);
    }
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
