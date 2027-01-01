pub mod api;
pub mod reports;
pub mod rules;
mod migrations;
use rusqlite::{Connection, Result};
use std::path::Path;
pub const SPEC: &str = include_str!("../project.json");

pub fn open(path: impl AsRef<Path>) -> Result<Connection> {
    let mut db = Connection::open(path)?;
    db.pragma_update(None, "foreign_keys", true)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let version: u32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let version = version as usize;
    if version > migrations::SQL.len() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    for sql in &migrations::SQL[version..] {
        tx.execute_batch(sql)?;
    }
    tx.pragma_update(None, "user_version", migrations::SQL.len() as i64)?;
    tx.commit()?;
    rules::install(&db)?;
    Ok(db)
}

#[cfg(test)]
mod checks;
