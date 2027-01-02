#[path = "migrations.rs"]
mod migrations;
use super::{Result, read};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

type Files = BTreeMap<String, String>;
const OUT: &str = "generated";
const MANIFEST: &str = ".manifest.json";

#[cfg(test)]
#[path = "../tests/generated/entity_state.rs"]
mod entity_state;

pub fn hash(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn scan(dir: &Path, base: &Path, files: &mut Files) -> Result<()> {
    for entry in dir.read_dir()? {
        let e = entry?;
        let p = e.path();
        let kind = e.file_type()?;
        if kind.is_dir() {
            scan(&p, base, files)?
        } else if kind.is_file() {
            let name = p
                .strip_prefix(base)?
                .to_str()
                .ok_or("invalid path")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            files.insert(name, fs::read_to_string(p)?);
        } else {
            return Err("links and special files forbidden".into());
        }
    }
    Ok(())
}
fn existing() -> Result<Files> {
    let root = Path::new(OUT);
    let mut old = Files::new();
    match root.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(old),
        Ok(m) if m.is_dir() => scan(root, root, &mut old)?,
        _ => return Err("invalid output directory".into()),
    }
    let manifest: Value = serde_json::from_str(&old.remove(MANIFEST).ok_or("unmanaged output")?)?;
    let recorded = manifest["files"].as_object().ok_or("invalid manifest")?;
    for (name, data) in &old {
        if recorded.get(name) != Some(&json!(hash(data))) {
            return Err(format!("generated file conflict: {name}").into());
        }
    }
    if old.len() != recorded.len() {
        return Err("missing generated file".into());
    }
    Ok(old)
}
fn render_entities(s: &Value) -> Result<Files> {
    let mut files = Files::new();
    let crate_name = s["project"].as_str().unwrap().replace('-', "_");
    files.insert("project.json".into(), serde_json::to_string_pretty(s)?);
    files.insert(
        "src/lib.rs".into(),
        include_str!("../templates/entity/lib.rs").into(),
    );
    files.insert(
        "src/reports.rs".into(),
        include_str!("../templates/entity/reports.rs").into(),
    );
    files.insert(
        "src/rules.rs".into(),
        include_str!("../templates/entity/rules.rs").into(),
    );
    files.insert(
        "src/api.rs".into(),
        include_str!("../templates/entity/api.rs").into(),
    );
    files.insert(
        "src/checks.rs".into(),
        include_str!("../templates/entity/checks.rs").into(),
    );
    files.insert(
        "src/preferences.rs".into(),
        include_str!("../templates/src/preferences.rs").into(),
    );
    files.insert(
        "src/main.rs".into(),
        include_str!("../templates/entity/main.rs").replace("payment_demo", &crate_name),
    );
    for (name, contents) in [
        (
            "web/package.json",
            include_str!("../templates/web/package.json"),
        ),
        (
            "web/package-lock.json",
            include_str!("../templates/web/package-lock.json"),
        ),
        (
            "web/tsconfig.json",
            include_str!("../templates/web/tsconfig.json"),
        ),
        (
            "web/vite.config.js",
            include_str!("../templates/web/vite.config.js"),
        ),
        (
            "web/index.html",
            include_str!("../templates/web/index.html"),
        ),
        ("web/i18n.ts", include_str!("../templates/web/i18n.ts")),
        (
            "web/settings.ts",
            include_str!("../templates/web/settings.ts"),
        ),
        ("web/main.ts", include_str!("../templates/entity/main.ts")),
        ("web/style.css", include_str!("../templates/web/style.css")),
        (
            "web/FONT-LICENSE.txt",
            include_str!("../templates/web/FONT-LICENSE.txt"),
        ),
    ] {
        files.insert(name.into(), contents.into());
    }
    for (name, content) in [
        ("Cargo.toml", include_str!("../templates/Cargo.toml")),
        ("Cargo.lock", include_str!("../templates/Cargo.lock")),
    ] {
        files.insert(
            name.into(),
            content.replace(
                "name = \"payment-demo\"",
                &format!("name = \"{}\"", s["project"].as_str().unwrap()),
            ),
        );
    }
    Ok(files)
}

fn render(s: &Value) -> Result<Files> {
    if s["payments"].as_array().is_some_and(Vec::is_empty) {
        return render_entities(s);
    }
    let mut files = Files::new();
    files.insert("project.json".into(), serde_json::to_string_pretty(s)?);
    files.insert(
        "src/lib.rs".into(),
        include_str!("../templates/src/lib.rs").into(),
    );
    files.insert(
        "src/api.rs".into(),
        include_str!("../templates/src/api.rs").into(),
    );
    files.insert(
        "src/checks.rs".into(),
        include_str!("../templates/src/checks.rs").into(),
    );
    files.insert(
        "src/main.rs".into(),
        include_str!("../templates/src/main.rs").replace(
            "payment_demo",
            &s["project"].as_str().unwrap().replace('-', "_"),
        ),
    );
    for (name, contents) in [
        (
            "web/package.json",
            include_str!("../templates/web/package.json"),
        ),
        (
            "web/package-lock.json",
            include_str!("../templates/web/package-lock.json"),
        ),
        (
            "web/tsconfig.json",
            include_str!("../templates/web/tsconfig.json"),
        ),
        (
            "web/vite.config.js",
            include_str!("../templates/web/vite.config.js"),
        ),
        (
            "web/index.html",
            include_str!("../templates/web/index.html"),
        ),
        ("web/i18n.ts", include_str!("../templates/web/i18n.ts")),
        (
            "web/settings.ts",
            include_str!("../templates/web/settings.ts"),
        ),
        ("web/main.ts", include_str!("../templates/web/main.ts")),
        ("web/style.css", include_str!("../templates/web/style.css")),
    ] {
        files.insert(name.into(), contents.into());
    }
    files.insert(
        "web/browser.mjs".into(),
        include_str!("../templates/web/browser.mjs").into(),
    );
    files.insert(
        "src/revenue.rs".into(),
        include_str!("../templates/src/revenue.rs").into(),
    );
    files.insert(
        "web/revenue.ts".into(),
        include_str!("../templates/web/revenue.ts").into(),
    );
    files.insert(
        "src/preferences.rs".into(),
        include_str!("../templates/src/preferences.rs").into(),
    );
    files.insert("src/stdio.rs".into(), include_str!("stdio.rs").into());
    files.insert(
        "src/runtime.rs".into(),
        include_str!("../templates/src/runtime.rs").replace(
            "payment_demo",
            &s["project"].as_str().unwrap().replace('-', "_"),
        ),
    );
    files.insert(
        "src/seed.rs".into(),
        include_str!("../templates/src/seed.rs").into(),
    );
    files.insert(
        "src/payment.rs".into(),
        include_str!("../templates/src/payment.rs").into(),
    );
    files.insert(
        "src/payment_postgres.rs".into(),
        include_str!("../templates/src/payment_postgres.rs").into(),
    );
    files.insert(
        "web/FONT-LICENSE.txt".into(),
        include_str!("../templates/web/FONT-LICENSE.txt").into(),
    );
    files.insert(
        "src/storage.rs".into(),
        include_str!("../templates/src/storage.rs").replace(
            "payment_demo",
            &s["project"].as_str().unwrap().replace('-', "_"),
        ),
    );
    files.insert(
        "src/export.rs".into(),
        include_str!("../templates/src/export.rs").into(),
    );
    files.insert(
        "src/server.rs".into(),
        include_str!("../templates/src/server.rs").into(),
    );
    let blocks = s.pointer("/pages/0/blocks").ok_or("a page is required")?;
    files.insert("web/layout.ts".into(),format!("import {{ref}} from 'vue'\nexport type Block={{type:string,bind?:string,permission?:string,source?:string,id?:string,filter?:string,default?:string}}\nexport const blocks=ref<Block[]>({blocks} as Block[])\n"));
    files.insert(
        "web/studio.ts".into(),
        "export const project=null\nexport const editor=()=>null\n".into(),
    );
    files.insert(
        "src/analytics.rs".into(),
        include_str!("../templates/src/analytics.rs").into(),
    );
    files.insert(
        "src/approval.rs".into(),
        include_str!("../templates/src/approval.rs").into(),
    );
    let mut client = include_str!("../templates/client.ts").to_string();
    for (op, method) in [
        ("list", "GET"),
        ("create", "POST"),
        ("update", "PUT"),
        ("delete", "DELETE"),
    ] {
        if s["roles"].as_object().unwrap().values().any(|r| {
            r["allow"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p == &format!("orders.{op}"))
        }) {
            if op == "list" {
                client.push_str("export const list = (page:number,q:string) => request<{orders:Order[],more:boolean,total:number}>(`/orders?page=${page}&q=${encodeURIComponent(q)}`)\n");
            } else {
                let args = if op == "delete" { "" } else { ",amount:number" };
                let body = if op == "delete" { "" } else { ",amount" };
                client.push_str(&format!("export const {op}Order = (id:string{args}) => request<{{id:string}}>(`/orders/${{encodeURIComponent(id)}}`,'{method}'{body})\n"));
            }
        }
    }
    files.insert("web/client.ts".into(), client);
    for (name, content) in [
        ("Cargo.toml", include_str!("../templates/Cargo.toml")),
        ("Cargo.lock", include_str!("../templates/Cargo.lock")),
    ] {
        files.insert(
            name.into(),
            content.replace(
                "name = \"payment-demo\"",
                &format!("name = \"{}\"", s["project"].as_str().unwrap()),
            ),
        );
    }
    Ok(files)
}
pub fn db_preview(dir: &Path, spec: &Value) -> Result<Value> {
    let mut old = Files::new();
    let gen_dir = dir.join(OUT);
    if let Ok(m) = gen_dir.symlink_metadata()
        && m.is_dir()
    {
        let mig_dir = gen_dir.join("migrations");
        if mig_dir.is_dir() {
            scan(&mig_dir, &gen_dir, &mut old)?;
        }
        let proj = gen_dir.join("project.json");
        if proj.is_file() {
            old.insert("project.json".into(), fs::read_to_string(proj)?);
        }
    }
    let applied: Vec<String> = old
        .keys()
        .filter(|k| k.starts_with("migrations/"))
        .cloned()
        .collect();
    let mut next = Files::new();
    let migration_error = migrations::generate(spec, &old, &mut next)
        .err()
        .map(|e| e.to_string());
    let pending: Vec<Value> = next
        .iter()
        .filter(|(k, v)| k.starts_with("migrations/") && old.get(*k) != Some(*v))
        .map(|(k, v)| json!({"file": k, "sql": v}))
        .collect();
    Ok(json!({
        "applied_migrations": applied,
        "pending_migrations": pending,
        "migration_error": migration_error,
    }))
}

pub fn run(expected: Option<&str>) -> Result<Value> {
    plan(read()?, expected)
}
pub fn preview(spec: Value) -> Result<Value> {
    plan(spec, None)
}
fn plan(spec: Value, expected: Option<&str>) -> Result<Value> {
    let revision = hash(&spec.to_string());
    if expected.is_some_and(|e| e != revision) {
        return Err("stale specification".into());
    }
    let old = existing()?;
    let mut files = render(&spec)?;
    migrations::generate(&spec, &old, &mut files)?;
    let added: Vec<_> = files.keys().filter(|k| !old.contains_key(*k)).collect();
    let removed: Vec<_> = old.keys().filter(|k| !files.contains_key(*k)).collect();
    let changed: Vec<_> = files
        .keys()
        .filter(|k| old.contains_key(*k) && old[*k] != files[*k])
        .collect();
    let diff = json!({"revision":revision,"added":added,"removed":removed,"changed":changed});
    if expected.is_none() || old == files {
        return Ok(diff);
    }
    let hashes: Files = files.iter().map(|(k, v)| (k.clone(), hash(v))).collect();
    files.insert(
        MANIFEST.into(),
        json!({"revision":revision,"template":env!("CARGO_PKG_VERSION"),"files":hashes})
            .to_string(),
    );
    let temp = tempfile::tempdir_in(".")?;
    let stage = temp.path().join("next");
    let check = temp.path().join("check");
    for dir in [&stage, &check] {
        for (name, data) in &files {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, data)?;
        }
    }
    check_build(&check)?;
    if read()? != spec || existing()? != old {
        return Err("project changed during build".into());
    }
    let backup = temp.path().join("previous");
    if !old.is_empty() {
        fs::rename(OUT, &backup)?;
    }
    if let Err(e) = fs::rename(&stage, OUT) {
        if !old.is_empty() && fs::rename(&backup, OUT).is_err() {
            return Err(format!("restore previous from {:?}", temp.keep()).into());
        }
        return Err(e.into());
    }
    Ok(diff)
}

fn check_build(check: &Path) -> Result<()> {
    for args in [
        &["ci", "--ignore-scripts", "--no-audit", "--no-fund"][..],
        &["run", "build"],
    ] {
        if !Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" })
            .args(args)
            .current_dir(check.join("web"))
            .output()?
            .status
            .success()
        {
            return Err("staged web build failed".into());
        }
    }
    if !Command::new("cargo")
        .args(["test", "--locked", "--quiet"])
        .current_dir(check)
        .output()?
        .status
        .success()
    {
        return Err("staged cargo test failed".into());
    }
    Ok(())
}

pub struct Preview {
    child: std::process::Child,
    _root: tempfile::TempDir,
}
impl Drop for Preview {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn isolated(studio: bool) -> Result<(tempfile::TempDir, Command)> {
    use std::process::Stdio;
    let spec = read()?;
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let mut files = render(&spec)?;
    migrations::generate(&spec, &Files::new(), &mut files)?;
    if studio {
        files.insert(
            "web/studio.ts".into(),
            format!(
                "let revision='{}'\nexport const project={}\n{}",
                hash(&spec.to_string()),
                spec["project"],
                include_str!("../templates/web/studio.ts")
            ),
        );
        let main = files.get_mut("src/main.rs").unwrap();
        *main = main.replace(
            "let routes = router(app)",
            "let routes = router(app).route(\"/studio\",axum::routing::post(save_layout))",
        );
        main.push_str(include_str!("../templates/studio.rs"));
    }
    for (name, data) in files {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, data)?;
    }
    check_build(dir)?;
    let target = dir.join("target");
    if !Command::new("cargo")
        .args(["build", "--locked"])
        .env("CARGO_TARGET_DIR", &target)
        .current_dir(dir)
        .output()?
        .status
        .success()
    {
        return Err("preview build failed".into());
    }
    let bin = target
        .join("debug")
        .join(spec["project"].as_str().unwrap())
        .with_extension(std::env::consts::EXE_EXTENSION);
    let mut cmd = Command::new(bin);
    cmd.current_dir(dir)
        .env_clear()
        .env("BUSINESS_ENGINE_HOME", dir.join("user-data"))
        .env("DEMO_ROLE", "manager")
        .env("DEMO_HEADLESS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Some(system) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", system);
    }
    Ok((root, cmd))
}

pub fn exercise(name: &str) -> Result<Value> {
    let (_root, mut cmd) = isolated(false)?;
    if name == "run_tests" {
        return Ok(json!({"passed":true}));
    }
    let output = cmd
        .arg("scenario")
        .stdout(std::process::Stdio::piped())
        .output()?;
    if !output.status.success() {
        return Err("sandbox scenario failed".into());
    }
    let report: Value = serde_json::from_slice(&output.stdout)?;
    if name == "verify_report" && report["net"] != 900 {
        return Err("expected TWD 900".into());
    }
    Ok(report)
}

pub fn launch() -> Result<(Preview, String)> {
    use std::io::{BufRead, BufReader};
    let (root, mut cmd) = isolated(false)?;
    let mut child = cmd.spawn()?;
    let stderr = child.stderr.take().unwrap();
    let preview = Preview { child, _root: root };
    let mut url = String::new();
    BufReader::new(stderr).read_line(&mut url)?;
    if !url.starts_with("http://127.0.0.1:") {
        return Err("preview failed to start".into());
    }
    Ok((preview, url.trim().into()))
}

#[path = "../templates/src/seed.rs"]
mod seed;
pub fn seed_summary() -> Result<Value> {
    let spec = read()?;
    let mut files = Files::new();
    migrations::generate(&spec, &Files::new(), &mut files)?;
    let mut db = rusqlite::Connection::open_in_memory()?;
    db.pragma_update(None, "foreign_keys", true)?;
    for (path, sql) in files {
        if path.starts_with("migrations/") {
            db.execute_batch(&sql)?;
        }
    }
    let count = seed::seed(&mut db, &spec["seed"])?;
    let (days, total): (i64, i64) = db.query_row(
        "SELECT count(distinct created_at),sum(amount) FROM orders",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(json!({"orders":count,"days":days,"total":total}))
}

fn reviewed() -> Result<Files> {
    let spec = read()?;
    let old = existing()?;
    let mut files = render(&spec)?;
    migrations::generate(&spec, &old, &mut files)?;
    if files != old {
        return Err("generate current revision first".into());
    }
    Ok(files)
}
pub fn export() -> Result<Value> {
    let files = reviewed()?;
    let out = Path::new("export");
    if out.try_exists()? || out.is_symlink() {
        return Err("export exists".into());
    }
    let temp = tempfile::tempdir_in(".")?;
    for (name, data) in files {
        let path = temp.path().join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, data)?;
    }
    fs::rename(temp.path(), out)?;
    Ok(json!({"path":"export"}))
}

pub fn build(release: bool) -> Result<Value> {
    let revision = hash(&read()?.to_string());
    run(Some(&revision))?;
    let root = tempfile::tempdir()?;
    let dir = root.path();
    for (name, data) in reviewed()? {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, data)?;
    }
    check_build(dir)?;
    let mut cmd = Command::new("cargo");
    cmd.args(["build", "--locked"])
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", dir.join("target"));
    if release {
        cmd.arg("--release");
    }
    if !cmd.output()?.status.success() {
        return Err("native build failed".into());
    }
    let spec = read()?;
    if hash(&spec.to_string()) != revision {
        return Err("spec changed during build".into());
    }
    let name = format!(
        "{}{}",
        spec["project"].as_str().unwrap(),
        std::env::consts::EXE_SUFFIX
    );
    let bin = dir
        .join("target")
        .join(if release { "release" } else { "debug" })
        .join(&name);
    let dest = Path::new("dist");
    if !dest.exists() {
        fs::create_dir(dest)?
    }
    if !dest.symlink_metadata()?.is_dir() {
        return Err("invalid dist".into());
    }
    let mut temp = tempfile::NamedTempFile::new_in(dest)?;
    fs::copy(bin, temp.path())?;
    temp.as_file_mut().sync_all()?;
    let output = dest.join(name);
    temp.persist(&output)?;
    Ok(json!({"path":output}))
}

pub fn studio() -> Result<()> {
    use std::process::Stdio;
    let (_temp, mut cmd) = isolated(true)?;
    let preferences = match std::env::var_os("BUSINESS_ENGINE_STUDIO_PREFERENCES") {
        Some(path) => std::path::absolute(path)?,
        None => super::platform::home_dir()?.join("preferences.sqlite"),
    };
    cmd.env("STUDIO_PREFERENCES", preferences)
        .env("PROJECT", std::env::current_dir()?)
        .env("BUILDER", std::env::current_exe()?)
        .stderr(Stdio::inherit());
    if std::env::var_os("DEMO_HEADLESS").is_none() {
        cmd.env_remove("DEMO_HEADLESS");
    }
    if !cmd.status()?.success() {
        return Err("Studio stopped".into());
    }
    Ok(())
}
