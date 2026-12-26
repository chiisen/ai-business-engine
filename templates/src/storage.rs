use rusqlite::{Connection, MAIN_DB, backup::Progress};
use std::{io, path::Path, process::Command};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub fn browse(url: &str) -> Result<()> {
    if std::env::var_os("DEMO_HEADLESS").is_some() {
        return Ok(());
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
    cmd.arg(url).spawn()?;
    Ok(())
}
fn totals(db: &Connection) -> Result<(i64, i64, i64, i64)> {
    if db.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? != 0x41424544
        || db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
    {
        return Err("invalid demo snapshot".into());
    }
    Ok(db.query_row("SELECT count(*),coalesce(sum(amount),0),(SELECT count(*) FROM ledger),(SELECT coalesce(sum(CASE kind WHEN 'captured' THEN amount ELSE -amount END),0) FROM ledger) FROM orders",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?)
}
pub fn maintain(db: &mut Connection, path: &Path, op: &str) -> Result<()> {
    let backup = path.with_file_name("backup.sqlite");
    if backup.is_symlink() {
        return Err("unsafe backup".into());
    }
    if op == "--backup" {
        if backup.exists() {
            return Err("move existing backup first".into());
        }
        db.backup(MAIN_DB, &backup, None::<fn(Progress)>)?;
        if totals(&Connection::open(&backup)?)? != totals(db)? {
            return Err("snapshot mismatch".into());
        }
        return Ok(());
    }
    eprintln!(
        "{op} 將替換 {} 內的展示交易。輸入 YES 確認",
        path.canonicalize()?.display()
    );
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    if line.trim() != "YES" {
        return Err("cancelled".into());
    }
    let mut source = if op == "--restore" {
        if !backup.is_file() {
            return Err("missing backup".into());
        }
        let copy = Connection::open(&backup)?;
        totals(&copy)?;
        if copy.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?
            != db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?
        {
            return Err("backup version mismatch".into());
        }
        copy
    } else {
        let fresh = payment_demo::open(":memory:")?;
        fresh.pragma_update(None, "application_id", 0x41424544)?;
        fresh
    };
    if op == "--reset" {
        super::seed::seed(&mut source, &payment_demo::api::SPEC["seed"])?;
    }
    let expected = totals(&source)?;
    let mut rollback = Connection::open_in_memory()?;
    fn replace(from: &Connection, to: &mut Connection) -> rusqlite::Result<()> {
        let backup = rusqlite::backup::Backup::new(from, to)?;
        backup.run_to_completion(128, std::time::Duration::from_millis(25), None)
    }
    replace(db, &mut rollback)?;
    replace(&source, db)?;
    if totals(db).ok() != Some(expected) {
        replace(&rollback, db)?;
        return Err("restore verification failed".into());
    }
    Ok(())
}
