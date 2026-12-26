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
    origin: Option<String>,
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
    authenticate(&s, &headers).await?;
    let busy = StatusCode::SERVICE_UNAVAILABLE;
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
    let origin = env::var("ABE_MCP_ORIGIN").ok();
    if origin
        .as_ref()
        .is_some_and(|o| !o.starts_with("https://") || !addr.ip().is_loopback())
    {
        return Err("isolated HTTPS origin required".into());
    }
    let enabled = origin.is_some();
    if enabled {
        let spec: Value = serde_json::from_str(include_str!("../project.json"))?;
        let role = setting("ABE_MCP_ROLE")?;
        let grants = |list: &Value| {
            list.as_array()
                .is_some_and(|a| a.iter().any(|v| v == "revenue.read"))
        };
        if spec["roles"][&role]["scope"] != "tenant"
            || !grants(&spec["roles"][&role]["allow"])
            || !grants(&spec["runtime_mcp"]["allow"])
        {
            return Err("remote reporting disabled".into());
        }
    }
    let state = Server {
        origin,
        db: Mutex::new(db),
        subject,
        key,
        validation,
        tenant,
        rate: std::sync::Mutex::new((Instant::now(), 0)),
    };
    let mut app = Router::new().route("/revenue", get(summary));
    if enabled {
        app = app.route("/mcp", axum::routing::post(remote));
    }
    let app = app.with_state(Arc::new(state));
    axum_server::bind_rustls(addr, tls)
        .serve(app.into_make_service())
        .await?;
    Ok(())
}

async fn authenticate(s: &Server, headers: &HeaderMap) -> Result<(), StatusCode> {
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

    let db = s.db.lock().await;
    if db.query_opt("SELECT 1 FROM principals WHERE account=current_user AND tenant_id::text=$1 AND row_security_active('ledger') AND has_table_privilege('ledger','SELECT')",&[&s.tenant]).await.map_err(|_|busy)?.is_none(){return Err(StatusCode::FORBIDDEN)}
    Ok(())
}

async fn remote(
    State(s): State<Arc<Server>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<axum::response::Response, StatusCode> {
    let result = rpc(&s, &headers, body).await;
    eprintln!(
        "mcp status={}",
        match &result {
            Ok(r) => r.status(),
            Err(status) => *status,
        }
    );
    result
}

async fn rpc(
    s: &Server,
    headers: &HeaderMap,
    body: Value,
) -> Result<axum::response::Response, StatusCode> {
    use axum::response::IntoResponse;
    let bad = StatusCode::BAD_REQUEST;
    let denied = StatusCode::FORBIDDEN;
    let busy = StatusCode::SERVICE_UNAVAILABLE;
    let header = |key: &str| headers.get(key).and_then(|h| h.to_str().ok());
    if header("origin") != s.origin.as_deref() {
        return Err(denied);
    }
    let accept = header("accept").ok_or(bad)?;
    if !accept.contains("application/json") || !accept.contains("text/event-stream") {
        return Err(StatusCode::NOT_ACCEPTABLE);
    }
    authenticate(s, headers).await?;
    let method = body["method"].as_str().ok_or(bad)?;
    if body["jsonrpc"] != "2.0"
        || method != "initialize" && header("mcp-protocol-version") != Some("2025-11-25")
    {
        return Err(bad);
    }
    if method == "notifications/initialized" && body.get("id").is_none() {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    let id = body.get("id").ok_or(bad)?;
    let result = match method {
        "initialize" => {
            json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"report-preview","version":"0.1.0"}})
        }
        "tools/list" => {
            json!({"tools":[{"name":"get_revenue_report","inputSchema":{"type":"object","properties":{"start":{"type":"string"},"end":{"type":"string"}},"required":["start","end"],"additionalProperties":false}}]})
        }
        "tools/call" if body["params"]["name"] == "get_revenue_report" => {
            let args = body["params"]["arguments"].as_object().ok_or(bad)?;
            if args.len() != 2 {
                return Err(denied);
            }
            let start = args.get("start").and_then(Value::as_str).ok_or(bad)?;
            let end = args.get("end").and_then(Value::as_str).ok_or(bad)?;
            if start >= end
                || start < "1980-01-01"
                || [start, end].iter().any(|d| {
                    d.len() != 10
                        || !d.bytes().enumerate().all(|(i, b)| {
                            if i == 4 || i == 7 {
                                b == b'-'
                            } else {
                                b.is_ascii_digit()
                            }
                        })
                })
            {
                return Err(bad);
            }
            let mut db = s.db.lock().await;
            let tx = db.transaction().await.map_err(|_| busy)?;
            tx.query_one("SELECT set_config('app.tenant',$1,true)", &[&s.tenant])
                .await
                .map_err(|_| busy)?;
            let rows=tx.query("SELECT (occurred_at AT TIME ZONE 'Asia/Taipei')::date::text,
 sum(CASE WHEN kind='captured' THEN amount ELSE 0 END)::bigint,
 sum(CASE WHEN kind='refunded' THEN amount ELSE 0 END)::bigint
 FROM ledger WHERE currency='TWD' AND (occurred_at AT TIME ZONE 'Asia/Taipei')::date >= $1::text::date AND (occurred_at AT TIME ZONE 'Asia/Taipei')::date < $2::text::date GROUP BY 1 ORDER BY 1",&[&start,&end]).await.map_err(|_|bad)?;
            let mut total = 0i64;
            let mut days = Vec::new();
            for r in rows {
                let captured: i64 = r.get(1);
                let refunded: i64 = r.get(2);
                let net = captured - refunded;
                total = total.checked_add(net).ok_or(bad)?;
                if captured > 9007199254740991
                    || refunded > 9007199254740991
                    || total.unsigned_abs() > 9007199254740991
                {
                    return Err(bad);
                }
                days.push(json!({"day":r.get::<_,String>(0),"captured":captured,"refunded":refunded,"net":net}));
            }
            tx.commit().await.map_err(|_| busy)?;
            let report = json!({"days":days,"net":total,"currency":"TWD"});
            json!({"content":[{"type":"text","text":report.to_string()}],"isError":false})
        }
        _ => return Err(denied),
    };
    Ok(Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response())
}
