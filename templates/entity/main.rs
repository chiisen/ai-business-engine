mod preferences;
use payment_demo::{
    api::{App, Identity, SPEC, router},
    open,
};
use std::sync::{Arc, Mutex};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let id = "00000000-0000-0000-0000-000000000001";
    let role = match std::env::var("APP_ROLE") {
        Ok(role) if SPEC["roles"].get(&role).is_some() => role,
        Err(std::env::VarError::NotPresent) => SPEC["roles"]
            .as_object()
            .and_then(|m| m.keys().next())
            .cloned()
            .ok_or("no role defined")?,
        _ => return Err("unknown APP_ROLE".into()),
    };
    let dir = std::path::Path::new(".app-data");
    if !dir.exists() {
        std::fs::create_dir(dir)?;
    }
    if !dir.symlink_metadata()?.is_dir() {
        return Err("invalid data directory".into());
    }
    let path = dir.join("app.sqlite");
    if path.is_symlink() {
        return Err("invalid database path".into());
    }
    let db = open(&path)?;
    db.execute("INSERT OR IGNORE INTO tenants(id) VALUES(?1)", [id])?;
    let session: String = db.query_row("SELECT lower(hex(randomblob(32)))", [], |r| r.get(0))?;
    let app = App {
        db: Arc::new(Mutex::new(db)),
        identity: Some(Identity {
            role,
            tenant: id.into(),
            user: id.into(),
        }),
    };
    let preferences = std::env::var_os("STUDIO_PREFERENCES")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| dir.join("preferences.sqlite"));
    let routes = router(app)
        .merge(preferences::routes(&preferences)?)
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
    let host = listener.local_addr()?.to_string();
    let origin = format!("http://{host}");
    eprintln!("{origin}");
    let routes = routes.layer(axum::middleware::from_fn(
        move |req: axum::extract::Request, next: axum::middleware::Next| {
            let origin = origin.clone();
            let host = host.clone();
            let session = session.clone();
            async move {
                use axum::http::StatusCode;
                let headers = req.headers();
                let header = |k: &str| headers.get(k).and_then(|v| v.to_str().ok());
                let index = req.uri().path() == "/" && req.method() == "GET";
                let cookie = format!("app={session}");
                if header("host") != Some(host.as_str())
                    || header("origin").is_some_and(|o| o != origin)
                    || header("sec-fetch-site")
                        .is_some_and(|s| !matches!(s, "same-origin" | "none"))
                    || (!index
                        && !header("cookie").is_some_and(|s| s.split("; ").any(|v| v == cookie)))
                    || (req.method() != "GET"
                        && (header("origin") != Some(origin.as_str())
                            || header("x-demo-request") != Some("1")))
                {
                    return Err(StatusCode::FORBIDDEN);
                }
                let mut response = next.run(req).await;
                if index {
                    response.headers_mut().insert(
                        "set-cookie",
                        format!("{cookie}; Path=/; HttpOnly; SameSite=Strict")
                            .parse()
                            .unwrap(),
                    );
                }
                response
                    .headers_mut()
                    .insert("x-frame-options", "DENY".parse().unwrap());
                Ok(response)
            }
        },
    ));
    axum::serve(listener, routes).await?;
    Ok(())
}
