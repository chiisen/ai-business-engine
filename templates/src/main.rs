mod preferences;
mod runtime;
mod seed;
#[cfg(feature = "server")]
mod server;
mod stdio;
mod storage;
use payment_demo::{
    api::{App, Identity, router},
    open,
};
use std::sync::{Arc, Mutex};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let id = "00000000-0000-0000-0000-000000000001";
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    let location = match args.first().map(String::as_str) {
        Some("--portable") => storage::DataLocation::Portable,
        Some("--user-data") => storage::DataLocation::User,
        _ => storage::DataLocation::Default,
    };
    if !matches!(location, storage::DataLocation::Default) {
        args.remove(0);
    }
    if args == ["server"] {
        #[cfg(feature = "server")]
        return server::start()
            .await
            .map_err(|_| "server unavailable; check configuration".into());
        #[cfg(not(feature = "server"))]
        return Err("server feature disabled".into());
    }
    let standalone = args == ["standalone"];
    if args == ["scenario"] {
        use payment_demo::{
            payment::{Event, refund, simulate},
            revenue::{Period, report},
        };
        let db = open(":memory:")?;
        db.execute("INSERT INTO tenants VALUES(?)", [id])?;
        db.execute("INSERT INTO orders(id,tenant_id,owner_id,status,amount,created_at) VALUES(?1,?1,?1,'pending',1200,'2026-01-31T15:00:00Z')",[id])?;
        let app = App {
            db: Arc::new(Mutex::new(db)),
            identity: Some(Identity {
                role: "manager".into(),
                tenant: id.into(),
                user: id.into(),
            }),
        };
        let event = |key: &str, amount: i64, time: &str| Event {
            order: id.into(),
            event: key.into(),
            key: key.into(),
            currency: "TWD".into(),
            outcome: "success".into(),
            amount,
            time: time.into(),
        };
        let payment = simulate(&app, event("pay", 1200, "2026-01-31T15:59:00Z"))
            .map_err(|_| "payment failed")?;
        let partial = refund(&app, event("refund", 300, "2026-01-31T16:01:00Z"))
            .map_err(|_| "refund failed")?;
        if payment.0["state"] != "success" || partial.0["state"] != "success" {
            return Err("scenario incomplete".into());
        }
        println!(
            "{}",
            report(
                &app,
                Period {
                    start: "2026-01-31".into(),
                    end: "2026-02-02".into()
                }
            )
            .map_err(|_| "report failed")?
            .0
        );
        return Ok(());
    }
    let review = matches!(args.as_slice(),[cmd,_] if cmd=="review");
    let mcp = match args.as_slice() {
        _ if review => false,
        [cmd, op]
            if cmd == "demo" && matches!(op.as_str(), "--backup" | "--restore" | "--reset") =>
        {
            false
        }
        [] => false,
        [s] if s == "demo" || standalone => false,
        [s] if s == "mcp" => true,
        _ => return Err("unsupported mode".into()),
    };
    let role = if review {
        "reviewer".into()
    } else if standalone {
        "sales".into()
    } else {
        match std::env::var("DEMO_ROLE") {
            Ok(role) if role == "sales" || role == "manager" => role,
            Err(std::env::VarError::NotPresent) if !mcp => "manager".into(),
            _ => return Err("set DEMO_ROLE to sales or manager".into()),
        }
    };
    let path = storage::database_path(standalone, location)?;
    let dir = path.parent().unwrap();
    let marker = if standalone { 0x41424553 } else { 0x41424544 };
    let existing = storage::regular_or_missing(&path)?;
    if existing {
        let check = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        if check.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? != marker {
            return Err("not a demo database".into());
        }
    }
    if !review && args.len() == 2 && !existing {
        return Err("no existing demo database".into());
    }
    std::fs::create_dir_all(dir)?;
    let lock_path = dir.join("demo.lock");
    storage::regular_or_missing(&lock_path)?;
    let lock = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    {
        if !review && args.len() == 2 {
            lock.try_lock()?
        } else {
            lock.try_lock_shared()?
        }
    }
    let mut db = open(&path)?;
    db.pragma_update(None, "application_id", marker)?;
    if !standalone {
        seed::seed(&mut db, &payment_demo::api::SPEC["seed"])?;
    }
    if !review && args.len() == 2 {
        return storage::maintain(&mut db, &path, &args[1]);
    }
    let session: String = db.query_row("SELECT lower(hex(randomblob(32)))", [], |r| r.get(0))?;

    let app = App {
        db: Arc::new(Mutex::new(db)),
        identity: Some(Identity {
            role,
            tenant: id.into(),
            user: id.into(),
        }),
    };
    if review {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            return Err("interactive review required".into());
        }
        let mut reviewer = app;
        reviewer.identity.as_mut().unwrap().user = "00000000-0000-0000-0000-000000000003".into();
        reviewer
            .authorize("checkout.review")
            .map_err(|_| "forbidden")?;
        let (transaction,amount,currency,expires):(String,i64,String,i64)=reviewer.db.lock().unwrap().query_row("SELECT transaction_id,amount,currency,expires FROM refund_requests WHERE tenant_id=? AND request_key=? AND status='pending'",[id,&args[1]],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        eprintln!(
            "模擬交易 {transaction:?}，退款 {amount} {currency:?}，期限 {expires}。請輸入 APPROVE 或 REJECT"
        );
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        let approve = match answer.trim() {
            "APPROVE" => true,
            "REJECT" => false,
            _ => return Err("cancelled".into()),
        };
        println!(
            "{}",
            payment_demo::approval::review(&reviewer, &args[1], approve)?
        );
        return Ok(());
    }
    if mcp {
        return runtime::serve(&app);
    }
    let preferences = std::env::var_os("STUDIO_PREFERENCES")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| dir.join("preferences.sqlite"));
    storage::regular_or_missing(&preferences)?;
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
    if storage::browse(&origin).is_err() {
        eprintln!("請用瀏覽器開啟上方網址");
    }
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
                let cookie = format!("demo={session}");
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
