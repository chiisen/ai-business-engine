use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Component, Path, PathBuf},
    process::Command,
};

use super::{Result, generate, init_from_template, read_at, save, templates, validate};

const MAX_BODY: usize = 65_536;
const MAX_RECENT: usize = 10;
const HTML: &str = include_str!("platform.html");

pub(crate) fn home_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("BUSINESS_ENGINE_HOME") {
        let path = std::path::absolute(dir)?;
        fs::create_dir_all(&path)?;
        return Ok(path);
    }
    let dir = std::env::home_dir()
        .ok_or("could not locate the user directory")?
        .join(".ai-business-engine");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn prefs_path(home: &Path) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("BUSINESS_ENGINE_STUDIO_PREFERENCES") {
        let path = std::path::absolute(path)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        return Ok(path);
    }
    Ok(home.join("preferences.sqlite"))
}

fn open_store(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS platform_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    Ok(db)
}

fn load_prefs(db: &Connection) -> Result<BTreeMap<String, String>> {
    let mut stmt = db.prepare("SELECT key, value FROM preferences")?;
    let map = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<BTreeMap<String, String>>>()?;
    Ok(map)
}

fn get_state(db: &Connection, key: &str) -> Result<Option<String>> {
    let mut stmt = db.prepare("SELECT value FROM platform_state WHERE key = ?1")?;
    let mut rows = stmt.query([key])?;
    Ok(rows.next()?.map(|r| r.get(0)).transpose()?)
}

fn set_state(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute(
        "INSERT INTO platform_state (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = ?2",
        [key, value],
    )?;
    Ok(())
}

fn record_project(db: &Connection, name: &str, path: &Path, spec_version: &str) -> Result<Value> {
    let canonical = path.canonicalize()?;
    let entry = json!({
        "name": name,
        "path": canonical.to_string_lossy(),
        "spec_version": spec_version,
    });
    let mut recent: Vec<Value> = get_state(db, "recent_projects")?
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    let target = entry["path"].as_str().unwrap_or("");
    recent.retain(|item| item["path"].as_str() != Some(target));
    recent.insert(0, entry.clone());
    recent.truncate(MAX_RECENT);
    set_state(db, "recent_projects", &serde_json::to_string(&recent)?)?;
    set_state(db, "current_project", &serde_json::to_string(&entry)?)?;
    Ok(entry)
}

fn project_db_path(dir: &Path, spec: &Value) -> Result<(String, PathBuf, i64)> {
    let has_payments = spec["payments"]
        .as_array()
        .is_some_and(|arr| !arr.is_empty());
    if has_payments {
        // 平台只管理目前專案自己的可攜資料，固定目錄由該成品 CLI 管理。
        for name in [".payment-demo", ".payment-standalone"] {
            match dir.join(name).symlink_metadata() {
                Ok(metadata) if metadata.is_dir() => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Ok(_) => return Err("invalid project database directory".into()),
                Err(error) => return Err(error.into()),
            }
        }
        let demo = dir.join(".payment-demo/demo.sqlite");
        if demo.exists() {
            return Ok(("demo".into(), demo, 0x41424544));
        }
        let standalone = dir.join(".payment-standalone/business.sqlite");
        if standalone.exists() {
            return Ok(("standalone".into(), standalone, 0x41424553));
        }
        Ok(("demo".into(), demo, 0x41424544))
    } else {
        Ok((
            "data_entity".into(),
            dir.join(".app-data/app.sqlite"),
            0x41424545,
        ))
    }
}

fn current_project_dir(db: &Connection) -> Result<Option<PathBuf>> {
    let Some(raw) = get_state(db, "current_project")? else {
        return Ok(None);
    };
    let val: Value = serde_json::from_str(&raw)?;
    let path = PathBuf::from(val["path"].as_str().unwrap_or(""));
    if path.as_os_str().is_empty()
        || has_parent_traversal(&path)
        || !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir())
    {
        return Err("project directory unavailable".into());
    }
    Ok(Some(path))
}

fn verify_sqlite_backup(path: &Path, expected_marker: i64) -> Result<()> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Err("backup file missing".into());
    }
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let marker: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    if marker != expected_marker {
        return Err("backup belongs to a different project or mode".into());
    }
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        return Err("backup integrity check failed".into());
    }
    if conn.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err("backup foreign key check failed".into());
    }
    Ok(())
}

fn state_json(db: &Connection, default_root: &Path) -> Result<Value> {
    let preferences = load_prefs(db)?;
    let mut current_project: Value = get_state(db, "current_project")?
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or(Value::Null);
    let mut current_spec = Value::Null;
    let mut current_revision = Value::Null;
    if let Some(p) = current_project["path"].as_str() {
        let dir = PathBuf::from(p);
        if let Ok(spec) = read_at(&dir) {
            current_revision = json!(generate::hash(&spec.to_string()));
            current_spec = spec;
            current_project["available"] = json!(true);
        } else {
            current_project["available"] = json!(false);
        }
    }
    let mut recent_projects: Vec<Value> = get_state(db, "recent_projects")?
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    for item in &mut recent_projects {
        let ok = item["path"]
            .as_str()
            .is_some_and(|p| Path::new(p).join("project.json").is_file());
        item["available"] = json!(ok);
    }
    Ok(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "commit": env!("ABE_GIT_SHA"),
        "preferences": preferences,
        "current_project": current_project,
        "current_spec": current_spec,
        "current_revision": current_revision,
        "recent_projects": recent_projects,
        "default_projects_dir": default_root.to_string_lossy(),
    }))
}

fn has_parent_traversal(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::ParentDir))
}

fn browse(url: &str) {
    if std::env::var_os("DEMO_HEADLESS").is_some() {
        return;
    }
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    if cmd.arg(url).spawn().is_err() {
        eprintln!("請用瀏覽器開啟上方網址");
    }
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some('a'..='z'))
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-'))
}

fn respond(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         X-Frame-Options: DENY\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn json_reply(stream: &mut TcpStream, status: &str, value: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    respond(stream, status, "application/json; charset=utf-8", &body)
}

fn handle(
    stream: &mut TcpStream,
    db: &Connection,
    default_root: &Path,
    host: &str,
    origin: &str,
) -> Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let mut headers = BTreeMap::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse::<usize>().unwrap_or(MAX_BODY + 1);
            }
            headers.insert(key, val);
        }
    }

    let req_host = headers.get("host").map(String::as_str);
    let req_origin = headers.get("origin").map(String::as_str);
    let sec_fetch = headers.get("sec-fetch-site").map(String::as_str);
    let csrf = headers.get("x-platform-request").map(String::as_str);
    if req_host != Some(host)
        || req_origin.is_some_and(|o| o != origin)
        || sec_fetch.is_some_and(|s| !matches!(s, "same-origin" | "none"))
        || (method != "GET" && (req_origin != Some(origin) || csrf != Some("1")))
    {
        json_reply(stream, "403 Forbidden", &json!({"error": "forbidden"}))?;
        return Ok(());
    }

    if content_length > MAX_BODY {
        json_reply(
            stream,
            "413 Payload Too Large",
            &json!({"error": "payload too large"}),
        )?;
        return Ok(());
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }

    match (method, path) {
        ("GET", "/") => {
            respond(
                stream,
                "200 OK",
                "text/html; charset=utf-8",
                HTML.as_bytes(),
            )?;
        }
        ("GET", "/api/state") => {
            let payload = state_json(db, default_root)?;
            json_reply(stream, "200 OK", &payload)?;
        }
        ("GET", "/api/templates") => {
            let list = templates::catalog()?;
            json_reply(stream, "200 OK", &json!({ "templates": list }))?;
        }
        ("GET", "/api/ai/config") => {
            let providers = json!([
                {
                    "id": "unconfigured",
                    "name_zh": "未設定（預設停用）",
                    "name_en": "Unconfigured (disabled)",
                    "credential_env": null,
                    "credential_present": false,
                    "paid": false,
                    "models": []
                },
                {
                    "id": "mock",
                    "name_zh": "模擬供應商（離線測試）",
                    "name_en": "Mock provider (offline)",
                    "credential_env": null,
                    "credential_present": true,
                    "paid": false,
                    "models": [
                        {"id": "mock-local", "label": "mock-local", "efforts": ["low", "medium", "high"], "note": "離線模擬，不送出任何資料"}
                    ]
                },
                {
                    "id": "openai",
                    "name_zh": "OpenAI（需環境變數憑證）",
                    "name_en": "OpenAI (env credential required)",
                    "credential_env": "OPENAI_API_KEY",
                    "credential_present": std::env::var_os("OPENAI_API_KEY").is_some(),
                    "paid": true,
                    "models": [
                        {"id": "gpt-4.1-mini", "label": "gpt-4.1-mini", "efforts": [], "note": "不支援思考強度參數"},
                        {"id": "o4-mini", "label": "o4-mini", "efforts": ["low", "medium", "high"], "note": "需有效憑證，不自動切換"}
                    ]
                }
            ]);
            let saved: Value = get_state(db, "ai_preferences")?
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_else(|| json!({"provider": "unconfigured", "model": "", "effort": ""}));
            json_reply(
                stream,
                "200 OK",
                &json!({"providers": providers, "selected": saved}),
            )?;
        }
        ("POST", "/api/ai/preferences") => {
            let value: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => {
                    json_reply(stream, "400 Bad Request", &json!({"error": "invalid json"}))?;
                    return Ok(());
                }
            };
            if value.get("api_key").is_some()
                || value.get("secret").is_some()
                || value.get("token").is_some()
            {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "credentials cannot be stored in platform preferences"}),
                )?;
                return Ok(());
            }
            let provider = value["provider"].as_str().unwrap_or("");
            let model = value["model"].as_str().unwrap_or("");
            let effort = value["effort"].as_str().unwrap_or("");
            let valid = matches!(
                (provider, model, effort),
                ("unconfigured", "", "")
                    | ("mock", "mock-local", "low" | "medium" | "high")
                    | ("openai", "gpt-4.1-mini", "")
                    | ("openai", "o4-mini", "low" | "medium" | "high")
            );
            if !valid {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "unsupported provider/model/effort combination"}),
                )?;
                return Ok(());
            }
            let saved = json!({"provider": provider, "model": model, "effort": effort});
            set_state(db, "ai_preferences", &serde_json::to_string(&saved)?)?;
            json_reply(stream, "200 OK", &json!({"selected": saved}))?;
        }
        ("POST", "/api/ai/probe") => {
            let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let saved: Value = get_state(db, "ai_preferences")?
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_else(|| json!({"provider": "unconfigured"}));
            let provider = saved["provider"].as_str().unwrap_or("unconfigured");
            if provider == "unconfigured" {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"status": "unconfigured", "fallback_used": false, "data_sent": false}),
                )?;
                return Ok(());
            }
            if provider != "mock" {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"status": "credential_required", "fallback_used": false, "data_sent": false}),
                )?;
                return Ok(());
            }
            let scenario = value["scenario"].as_str().unwrap_or("ok");
            let (status, code) = match scenario {
                "ok" => ("200 OK", "ok"),
                "unauthorized" => ("401 Unauthorized", "unauthorized"),
                "rate_limited" => ("429 Too Many Requests", "rate_limited"),
                "timeout" => ("504 Gateway Timeout", "timeout"),
                _ => ("400 Bad Request", "unknown_scenario"),
            };
            json_reply(
                stream,
                status,
                &json!({
                    "status": code,
                    "provider": "mock",
                    "fallback_used": false,
                    "data_sent": false
                }),
            )?;
        }
        ("GET", "/api/projects/database") => {
            let Some(dir) = current_project_dir(db)? else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "no current project"}),
                )?;
                return Ok(());
            };
            let spec = read_at(&dir)?;
            let (mode, db_path, marker) = project_db_path(&dir, &spec)?;
            let exists = fs::symlink_metadata(&db_path).is_ok_and(|m| m.is_file());
            let backup_path = db_path.with_file_name("backup.sqlite");
            let backup_exists = fs::symlink_metadata(&backup_path).is_ok_and(|m| m.is_file());
            let user_version = if exists {
                Connection::open_with_flags(&db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .and_then(|c| c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)))
                    .ok()
            } else {
                None
            };
            let preview = generate::db_preview(&dir, &spec)?;
            let mut tables: Vec<Value> = spec["entities"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| {
                    json!({
                        "id": e["id"],
                        "fields": e["fields"],
                        "required": e.get("required").cloned().unwrap_or(Value::Null),
                        "unique": e.get("unique").cloned().unwrap_or(Value::Null),
                        "references": e.get("references").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect();
            if spec["payments"].as_array().is_some_and(|a| !a.is_empty()) {
                for sys in [
                    "tenants",
                    "ledger",
                    "attempts",
                    "export_audit",
                    "refund_requests",
                ] {
                    tables.push(json!({"id": sys, "system": true}));
                }
            } else {
                tables.push(json!({"id": "tenants", "system": true}));
            }
            let pg_configured = std::env::var_os("ABE_DATABASE").is_some()
                || std::env::var_os("DATABASE_URL").is_some();
            json_reply(
                stream,
                "200 OK",
                &json!({
                    "mode": mode,
                    "db_exists": exists,
                    "db_path": db_path.strip_prefix(&dir).unwrap_or(&db_path).to_string_lossy(),
                    "application_id": format!("0x{marker:x}"),
                    "user_version": user_version,
                    "backup_exists": backup_exists,
                    "tables": tables,
                    "applied_migrations": preview["applied_migrations"],
                    "pending_migrations": preview["pending_migrations"],
                    "migration_error": preview["migration_error"],
                    "postgres_status": {
                        "configured": pg_configured,
                        "mode": "readonly_preview_only"
                    }
                }),
            )?;
        }
        ("POST", "/api/projects/database/backup") => {
            let Some(dir) = current_project_dir(db)? else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "no current project"}),
                )?;
                return Ok(());
            };
            let spec = read_at(&dir)?;
            let (_mode, db_path, marker) = project_db_path(&dir, &spec)?;
            if !fs::symlink_metadata(&db_path).is_ok_and(|m| m.is_file()) {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "database not initialized"}),
                )?;
                return Ok(());
            }
            let backup_path = db_path.with_file_name("backup.sqlite");
            if backup_path.try_exists()? || backup_path.is_symlink() {
                json_reply(
                    stream,
                    "409 Conflict",
                    &json!({"error": "backup already exists"}),
                )?;
                return Ok(());
            }
            if marker != 0x41424545 {
                if let Err(err) = verify_sqlite_backup(&db_path, marker) {
                    json_reply(
                        stream,
                        "400 Bad Request",
                        &json!({"error": err.to_string()}),
                    )?;
                    return Ok(());
                }
            }
            let conn = Connection::open(&db_path)?;
            let escaped = backup_path.to_string_lossy().replace('\'', "''");
            conn.execute_batch(&format!("VACUUM INTO '{escaped}'"))?;
            json_reply(stream, "201 Created", &json!({"backup": true}))?;
        }
        ("POST", "/api/projects/database/restore") => {
            let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            if value["confirm"] != true {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "confirmation required"}),
                )?;
                return Ok(());
            }
            let Some(dir) = current_project_dir(db)? else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "no current project"}),
                )?;
                return Ok(());
            };
            let spec = read_at(&dir)?;
            let (_mode, db_path, marker) = project_db_path(&dir, &spec)?;
            let backup_path = db_path.with_file_name("backup.sqlite");
            if let Err(err) = verify_sqlite_backup(&backup_path, marker) {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": err.to_string()}),
                )?;
                return Ok(());
            }
            if db_path.is_symlink() {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "invalid database path"}),
                )?;
                return Ok(());
            }
            let parent = db_path.parent().unwrap();
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            fs::copy(&backup_path, temp.path())?;
            temp.as_file_mut().sync_all()?;
            temp.persist(&db_path)?;
            json_reply(stream, "200 OK", &json!({"restored": true}))?;
        }
        ("POST", "/api/preferences") => {
            let value: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => {
                    json_reply(stream, "400 Bad Request", &json!({"error": "invalid json"}))?;
                    return Ok(());
                }
            };
            let field = value["field"].as_str().unwrap_or("");
            let setting = value["value"].as_str().unwrap_or("");
            let valid = matches!(
                (field, setting),
                ("theme", "system" | "light" | "dark") | ("language", "zh-TW" | "en")
            );
            if !valid {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "invalid preference"}),
                )?;
                return Ok(());
            }
            db.execute(
                "INSERT INTO preferences VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = ?2",
                [field, setting],
            )?;
            respond(stream, "204 No Content", "text/plain", b"")?;
        }
        ("POST", "/api/projects/create") => {
            let value: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => {
                    json_reply(stream, "400 Bad Request", &json!({"error": "invalid json"}))?;
                    return Ok(());
                }
            };
            let name = value["name"].as_str().unwrap_or("").trim();
            if !valid_name(name) {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "invalid project name"}),
                )?;
                return Ok(());
            }
            let parent = match value["parent"].as_str().map(str::trim) {
                Some(raw) if !raw.is_empty() => {
                    let p = PathBuf::from(raw);
                    if has_parent_traversal(&p)
                        || !fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir())
                    {
                        json_reply(
                            stream,
                            "400 Bad Request",
                            &json!({"error": "parent directory unavailable"}),
                        )?;
                        return Ok(());
                    }
                    p
                }
                _ => {
                    fs::create_dir_all(default_root)?;
                    default_root.to_path_buf()
                }
            };
            let template_id = value["template"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("payment-demo");
            if templates::find(template_id).is_err() {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "unknown template"}),
                )?;
                return Ok(());
            }
            let target = parent.join(name);
            if target.try_exists()? || target.is_symlink() {
                json_reply(
                    stream,
                    "409 Conflict",
                    &json!({"error": "project directory already exists"}),
                )?;
                return Ok(());
            }
            let spec = init_from_template(&target, name, template_id)?;
            let version = spec["spec_version"].as_str().unwrap_or("0.1");
            record_project(db, name, &target, version)?;
            let payload = state_json(db, default_root)?;
            json_reply(stream, "201 Created", &payload)?;
        }
        ("POST", "/api/projects/open") => {
            let value: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => {
                    json_reply(stream, "400 Bad Request", &json!({"error": "invalid json"}))?;
                    return Ok(());
                }
            };
            let raw = value["path"].as_str().unwrap_or("").trim();
            if raw.is_empty() {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "project path required"}),
                )?;
                return Ok(());
            }
            let dir = PathBuf::from(raw);
            if has_parent_traversal(&dir) || !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "project directory unavailable"}),
                )?;
                return Ok(());
            }
            let spec = match read_at(&dir) {
                Ok(s) => s,
                Err(_) => {
                    json_reply(
                        stream,
                        "400 Bad Request",
                        &json!({"error": "invalid or missing project.json"}),
                    )?;
                    return Ok(());
                }
            };
            let name = spec["project"].as_str().unwrap_or("project");
            let version = spec["spec_version"].as_str().unwrap_or("0.1");
            record_project(db, name, &dir, version)?;
            let payload = state_json(db, default_root)?;
            json_reply(stream, "200 OK", &payload)?;
        }
        ("POST", "/api/projects/save") => {
            let value: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => {
                    json_reply(stream, "400 Bad Request", &json!({"error": "invalid json"}))?;
                    return Ok(());
                }
            };
            let current: Value = match get_state(db, "current_project")?
                .and_then(|raw| serde_json::from_str(&raw).ok())
            {
                Some(v) => v,
                None => {
                    json_reply(
                        stream,
                        "400 Bad Request",
                        &json!({"error": "no current project"}),
                    )?;
                    return Ok(());
                }
            };
            let dir = PathBuf::from(current["path"].as_str().unwrap_or(""));
            if has_parent_traversal(&dir) || !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "project directory unavailable"}),
                )?;
                return Ok(());
            }
            let existing = read_at(&dir)?;
            let expected = value["revision"].as_str().unwrap_or("");
            if expected != generate::hash(&existing.to_string()) {
                json_reply(
                    stream,
                    "409 Conflict",
                    &json!({"error": "revision conflict"}),
                )?;
                return Ok(());
            }
            let next_spec = value["spec"].clone();
            if next_spec["project"] != existing["project"] {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "project id cannot change"}),
                )?;
                return Ok(());
            }
            if let Err(err) = validate(&next_spec) {
                json_reply(stream, "400 Bad Request", &json!({"error": err}))?;
                return Ok(());
            }
            save(&dir, &next_spec, false)?;
            let payload = state_json(db, default_root)?;
            json_reply(stream, "200 OK", &payload)?;
        }
        ("POST", "/api/projects/close") => {
            db.execute(
                "DELETE FROM platform_state WHERE key = 'current_project'",
                [],
            )?;
            let payload = state_json(db, default_root)?;
            json_reply(stream, "200 OK", &payload)?;
        }
        ("POST", "/api/projects/ai-propose") => {
            let value: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => {
                    json_reply(stream, "400 Bad Request", &json!({"error": "invalid json"}))?;
                    return Ok(());
                }
            };
            let Some(dir) = current_project_dir(db)? else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "no current project"}),
                )?;
                return Ok(());
            };
            let ai: Value = get_state(db, "ai_preferences")?
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_else(|| json!({"provider": "unconfigured", "model": ""}));
            let provider = ai["provider"].as_str().unwrap_or("unconfigured");
            if provider != "mock" {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "enable mock AI provider in settings first", "data_sent": false}),
                )?;
                return Ok(());
            }
            let current = read_at(&dir)?;
            let revision = generate::hash(&current.to_string());
            let prompt = value["prompt"].as_str().unwrap_or("").trim();
            if value.get("proposed_spec").is_none() && prompt.chars().count() < 4 {
                json_reply(
                    stream,
                    "200 OK",
                    &json!({
                        "clarify": true,
                        "question": "請說明要修改哪個區塊或標題（例如：「標題改為 營運後台」或「啟用營收匯出」）。",
                        "model": ai["model"],
                        "data_scope": "project.json"
                    }),
                )?;
                return Ok(());
            }
            let mut next = if let Some(proposed) = value.get("proposed_spec") {
                proposed.clone()
            } else {
                let mut draft = current.clone();
                if let Some(rest) = prompt
                    .strip_prefix("標題改為")
                    .or_else(|| prompt.strip_prefix("title:"))
                {
                    let title = rest.trim();
                    if !title.is_empty()
                        && let Some(slot) = draft.pointer_mut("/pages/0/title")
                    {
                        *slot = json!(title);
                    }
                } else if prompt.contains("匯出") || prompt.to_ascii_lowercase().contains("export")
                {
                    if let Some(report) = draft.pointer_mut("/reports/0") {
                        report["export"] = json!(["csv", "xlsx"]);
                    }
                    if let Some(allow) = draft
                        .pointer_mut("/roles/manager/allow")
                        .and_then(Value::as_array_mut)
                        && !allow.iter().any(|v| v == "revenue.export")
                    {
                        allow.push(json!("revenue.export"));
                    }
                } else {
                    json_reply(
                        stream,
                        "200 OK",
                        &json!({
                            "clarify": true,
                            "question": "無法判定目標變更。請明確指定「標題改為 新標題」或「啟用營收匯出」。",
                            "model": ai["model"],
                            "data_scope": "project.json"
                        }),
                    )?;
                    return Ok(());
                }
                draft
            };
            if next["project"] != current["project"] {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"valid": false, "error": "/project: project id cannot change"}),
                )?;
                return Ok(());
            }
            // Enforce mock-only safeguard even in AI proposals.
            if let Some(payments) = next["payments"].as_array_mut() {
                for p in payments {
                    if p.get("provider").and_then(Value::as_str) == Some("live") {
                        json_reply(
                            stream,
                            "400 Bad Request",
                            &json!({"valid": false, "error": "/payments: live provider forbidden"}),
                        )?;
                        return Ok(());
                    }
                }
            }
            match validate(&next) {
                Ok(()) => json_reply(
                    stream,
                    "200 OK",
                    &json!({
                        "valid": true,
                        "clarify": false,
                        "revision": revision,
                        "model": ai["model"],
                        "data_scope": "project.json",
                        "before": current,
                        "proposed_spec": next
                    }),
                )?,
                Err(err) => json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"valid": false, "error": err}),
                )?,
            }
        }
        ("POST", "/api/projects/ai-undo") => {
            let Some(dir) = current_project_dir(db)? else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "no current project"}),
                )?;
                return Ok(());
            };
            let undo_path = dir.join(".undo.json");
            if !fs::symlink_metadata(&undo_path).is_ok_and(|m| m.is_file()) {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "no undo history available"}),
                )?;
                return Ok(());
            }
            let record: Value = serde_json::from_slice(&fs::read(&undo_path)?)?;
            let current = read_at(&dir)?;
            if record["after"] != generate::hash(&current.to_string()) {
                json_reply(
                    stream,
                    "409 Conflict",
                    &json!({"error": "revision conflict"}),
                )?;
                return Ok(());
            }
            let before = &record["spec"];
            validate(before)?;
            save(&dir, before, false)?;
            let payload = state_json(db, default_root)?;
            json_reply(stream, "200 OK", &payload)?;
        }
        ("GET", "/api/projects/release-status") => {
            let Some(dir) = current_project_dir(db)? else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "no current project"}),
                )?;
                return Ok(());
            };
            let spec = read_at(&dir)?;
            let revision = generate::hash(&spec.to_string());
            let name = spec["project"].as_str().unwrap_or("app");
            let bin = dir
                .join("dist")
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            let has_cargo = Command::new("cargo")
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success());
            let npm_cmd = if cfg!(windows) { "npm.cmd" } else { "npm" };
            let has_npm = Command::new(npm_cmd)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success());
            json_reply(
                stream,
                "200 OK",
                &json!({
                    "project": name,
                    "spec_version": spec["spec_version"],
                    "revision": revision,
                    "toolchains": {
                        "cargo": has_cargo,
                        "npm": has_npm
                    },
                    "artifacts": {
                        "generated": dir.join("generated").is_dir(),
                        "export": dir.join("export").is_dir(),
                        "binary": bin.is_file(),
                        "binary_path": bin.is_file().then(|| format!("dist/{name}{}", std::env::consts::EXE_SUFFIX)),
                    },
                    "release_gate": {
                        "targets": ["linux-x64", "windows-x64", "macos-arm64"],
                        "workflow": ".github/workflows/native.yml",
                        "protected_environment": "release",
                        "reviewer_required": true,
                        "live_payments_blocked": true,
                        "publish_enabled": false
                    }
                }),
            )?;
        }
        ("POST", "/api/projects/build") => {
            let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let mode = value["mode"].as_str().unwrap_or("build");
            let Some(dir) = current_project_dir(db)? else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "no current project"}),
                )?;
                return Ok(());
            };
            let spec = read_at(&dir)?;
            let Some(parent) = dir.parent() else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "invalid project path"}),
                )?;
                return Ok(());
            };
            let Some(dir_name) = dir.file_name().and_then(|n| n.to_str()) else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "invalid project name"}),
                )?;
                return Ok(());
            };
            if mode == "export" {
                if dir.join("export").exists() {
                    json_reply(
                        stream,
                        "409 Conflict",
                        &json!({"error": "export directory already exists"}),
                    )?;
                    return Ok(());
                }
                let exe = std::env::current_exe()?;
                let rev = generate::hash(&spec.to_string());
                let mut child = Command::new(exe)
                    .arg("mcp")
                    .current_dir(&dir)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .spawn()?;
                if let Some(mut stdin) = child.stdin.take() {
                    for req in [
                        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
                        json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}}),
                        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"generate_code","arguments":{"revision":rev}}}),
                        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"export_project","arguments":{}}}),
                    ] {
                        let _ = writeln!(stdin, "{req}");
                    }
                }
                let out = child.wait_with_output()?;
                if !out.status.success() || !dir.join("export").is_dir() {
                    json_reply(
                        stream,
                        "500 Internal Server Error",
                        &json!({"error": "source export failed; previous artifacts preserved"}),
                    )?;
                    return Ok(());
                }
                json_reply(
                    stream,
                    "200 OK",
                    &json!({"mode": "export", "path": "export"}),
                )?;
            } else if mode == "binary" {
                let exe = std::env::current_exe()?;
                let out = Command::new(exe)
                    .args(["build", dir_name])
                    .current_dir(parent)
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .output()?;
                if !out.status.success() {
                    json_reply(
                        stream,
                        "500 Internal Server Error",
                        &json!({"error": "native build failed; previous artifacts preserved"}),
                    )?;
                    return Ok(());
                }
                let name = spec["project"].as_str().unwrap_or("app");
                json_reply(
                    stream,
                    "200 OK",
                    &json!({
                        "mode": "binary",
                        "path": format!("dist/{name}{}", std::env::consts::EXE_SUFFIX)
                    }),
                )?;
            } else {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "unsupported build mode"}),
                )?;
            }
        }
        ("POST", "/api/projects/release") => {
            let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            if value["confirm"] != true {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "explicit confirmation required"}),
                )?;
                return Ok(());
            }
            json_reply(
                stream,
                "403 Forbidden",
                &json!({
                    "error": "protected release gate active: requires native.yml 3-platform checks and approved release environment",
                    "published": false
                }),
            )?;
        }
        ("POST", "/api/projects/studio") => {
            let current: Value = match get_state(db, "current_project")?
                .and_then(|raw| serde_json::from_str(&raw).ok())
            {
                Some(v) => v,
                None => {
                    json_reply(
                        stream,
                        "400 Bad Request",
                        &json!({"error": "no current project"}),
                    )?;
                    return Ok(());
                }
            };
            let dir = PathBuf::from(current["path"].as_str().unwrap_or(""));
            if has_parent_traversal(&dir) || !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "project directory unavailable"}),
                )?;
                return Ok(());
            }
            let spec = read_at(&dir)?;
            if spec["payments"].as_array().is_none_or(Vec::is_empty) {
                json_reply(
                    stream,
                    "400 Bad Request",
                    &json!({"error": "studio preview requires payment project"}),
                )?;
                return Ok(());
            }
            let exe = std::env::current_exe()?;
            let mut cmd = Command::new(exe);
            cmd.arg("studio").current_dir(&dir);
            cmd.spawn()?;
            json_reply(stream, "202 Accepted", &json!({"launched": true}))?;
        }
        _ => {
            json_reply(stream, "404 Not Found", &json!({"error": "not found"}))?;
        }
    }
    Ok(())
}

pub fn serve() -> Result<()> {
    let home = home_dir()?;
    let default_root = home.join("projects");
    let db = open_store(&prefs_path(&home)?)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let host = listener.local_addr()?.to_string();
    let origin = format!("http://{host}");
    eprintln!("{origin}");
    eprintln!(
        "business-engine v{} ({})",
        env!("CARGO_PKG_VERSION"),
        env!("ABE_GIT_SHA")
    );
    browse(&origin);
    for incoming in listener.incoming() {
        let mut stream = match incoming {
            Ok(s) => s,
            Err(_) => continue,
        };
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(5)));
        if let Err(err) = handle(&mut stream, &db, &default_root, &host, &origin) {
            let _ = json_reply(
                &mut stream,
                "500 Internal Server Error",
                &json!({"error": err.to_string()}),
            );
        }
    }
    Ok(())
}
