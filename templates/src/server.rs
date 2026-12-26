use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use axum_server::tls_rustls::RustlsConfig;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    net::SocketAddr,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;
use tokio_postgres::{Client, Config, NoTls};

struct Server {
    db: Mutex<Client>,
    key: DecodingKey,
    validation: Validation,
    subject: String,
    tenant: String,
    rate: std::sync::Mutex<(Instant, u32)>,
}
#[derive(Deserialize)]
struct Claims {
    sub: String,
    scope: String,
    auth_time: u64,
}
async fn summary(
    State(s): State<Arc<Server>>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    let denied = StatusCode::UNAUTHORIZED;
    let busy = StatusCode::SERVICE_UNAVAILABLE;
    {
        let mut rate = s.rate.lock().map_err(|_| busy)?;
        if rate.0.elapsed().as_secs() >= 60 {
            *rate = (Instant::now(), 0)
        }
        if rate.1 >= 60 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        rate.1 += 1;
    }
    let token = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(denied)?;
    let c = decode::<Claims>(token, &s.key, &s.validation)
        .map_err(|_| denied)?
        .claims;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| busy)?
        .as_secs();
    if c.sub != s.subject
        || !c.scope.split_whitespace().any(|p| p == "revenue.read")
        || now.checked_sub(c.auth_time).is_none_or(|age| age > 300)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut db = s.db.lock().await;
    let tx = db.transaction().await.map_err(|_| busy)?;
    tx.query_one("SELECT set_config('app.tenant',$1,true)", &[&s.tenant])
        .await
        .map_err(|_| busy)?;
    let rows=tx.query("SELECT currency,sum(CASE kind WHEN 'captured' THEN amount ELSE -amount END)::text FROM ledger GROUP BY currency ORDER BY currency",&[]).await.map_err(|_|busy)?;
    tx.commit().await.map_err(|_| busy)?;
    eprintln!("revenue.read allowed");
    Ok(Json(json!(
        rows.iter()
            .map(|row| json!({"currency":row.get::<_,String>(0),"net":row.get::<_,String>(1)}))
            .collect::<Vec<_>>()
    )))
}

pub async fn start() -> Result<(), Box<dyn std::error::Error>> {
    let setting = |name: &str| {
        env::var(name)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or("missing configuration")
    };
    let addr: SocketAddr = setting("ABE_LISTEN")?.parse()?;
    let issuer = setting("ABE_ISSUER")?;
    if !issuer.starts_with("https://") || addr.port() == 0 {
        return Err("invalid server configuration".into());
    }
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_required_spec_claims(&["iss", "aud", "exp", "sub"]);
    validation.set_audience(&[setting("ABE_AUDIENCE")?]);
    validation.set_issuer(&[issuer]);
    validation.validate_nbf = true;
    validation.leeway = 0;
    let key = DecodingKey::from_rsa_pem(&std::fs::read(setting("ABE_OIDC_PUBLIC_KEY")?)?)?;
    let tls =
        RustlsConfig::from_pem_file(setting("ABE_TLS_CERT")?, setting("ABE_TLS_KEY")?).await?;
    let subject = setting("ABE_SUBJECT")?;
    let mut cfg = Config::new();
    let socket = setting("ABE_PG_SOCKET")?;
    if !socket.starts_with('/') || !std::path::Path::new(&socket).is_dir() {
        return Err("local PG socket required".into());
    }
    cfg.host(&socket)
        .dbname(&setting("ABE_DATABASE")?)
        .user(&setting("ABE_DB_USER")?);
    let (db, connection) = cfg.connect(NoTls).await?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let tenant:String=db.query_one("SELECT tenant_id::text FROM principals WHERE account=current_user AND row_security_active('ledger') AND NOT has_table_privilege('ledger','INSERT,UPDATE,DELETE,TRUNCATE')",&[]).await?.get(0);
    let state = Server {
        db: Mutex::new(db),
        subject,
        key,
        validation,
        tenant,
        rate: std::sync::Mutex::new((Instant::now(), 0)),
    };
    let app = Router::new()
        .route("/revenue", get(summary))
        .with_state(Arc::new(state));
    axum_server::bind_rustls(addr, tls)
        .serve(app.into_make_service())
        .await?;
    Ok(())
}
