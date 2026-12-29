use rusqlite::{Connection, MAIN_DB, backup::Progress};
use std::{env, fs, io, path::{Path, PathBuf}, process::Command};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub enum DataLocation {
    Default,
    Portable,
    User,
}

fn check_directory(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err("invalid data directory".into()),
        Err(error) => Err(error.into()),
    }
}

pub fn database_path(standalone: bool, location: DataLocation) -> Result<PathBuf> {
    let (legacy, mode, file) = if standalone {
        (".payment-standalone", "standalone", "business.sqlite")
    } else {
        (".payment-demo", "demo", "demo.sqlite")
    };
    let legacy = env::current_dir()?.join(legacy);
    if matches!(location, DataLocation::Portable) {
        check_directory(&legacy)?;
        return Ok(legacy.join(file));
    }
    if matches!(location, DataLocation::Default) {
        match legacy.symlink_metadata() {
            Ok(_) => return Err(format!(
                "發現舊資料目錄 {}。請用 --portable 明確使用舊目錄，或用 --user-data 明確使用固定資料目錄。",
                legacy.display()
            ).into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut dir = match env::var_os("BUSINESS_ENGINE_HOME") {
        Some(path) => PathBuf::from(path),
        None => env::home_dir().ok_or("could not locate the user directory")?.join(".ai-business-engine"),
    };
    if !dir.is_absolute() {
        return Err("BUSINESS_ENGINE_HOME must be an absolute path".into());
    }
    // 固定目錄的既有子路徑若是連結，不能沿用後寫到其他應用的資料。
    check_directory(&dir)?;
    for component in ["apps", env!("CARGO_PKG_NAME"), mode] {
        dir.push(component);
        check_directory(&dir)?;
    }
    Ok(dir.join(file))
}

pub fn regular_or_missing(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Ok(_) => Err("invalid data file path".into()),
        Err(error) => Err(error.into()),
    }
}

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
    let has_backup = regular_or_missing(&backup)?;
    if op == "--backup" {
        if has_backup {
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
        if !has_backup {
            return Err("missing backup".into());
        }
        let copy = Connection::open_with_flags(&backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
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
