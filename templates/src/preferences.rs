use axum::{Extension, Json, Router, http::StatusCode, routing::get};
use rusqlite::Connection;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
};

type Store = Arc<Mutex<Connection>>;

#[derive(Deserialize)]
#[serde(tag = "field", content = "value", rename_all = "snake_case")]
enum Change {
    Theme(Theme),
    Language(Language),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Deserialize)]
enum Language {
    #[serde(rename = "zh-TW")]
    TraditionalChinese,
    #[serde(rename = "en")]
    English,
}

pub fn routes(path: &Path) -> rusqlite::Result<Router> {
    let db = Connection::open(path)?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
    )?;
    Ok(Router::new()
        .route("/preferences", get(read).post(write))
        .layer(Extension(Arc::new(Mutex::new(db)))))
}

async fn read(
    Extension(store): Extension<Store>,
) -> Result<Json<BTreeMap<String, String>>, StatusCode> {
    let db = store
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let error = |_| StatusCode::INTERNAL_SERVER_ERROR;
    let mut statement = db
        .prepare("SELECT key, value FROM preferences")
        .map_err(error)?;
    let values = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(error)?;
    Ok(Json(values))
}

async fn write(
    Extension(store): Extension<Store>,
    Json(change): Json<Change>,
) -> Result<StatusCode, StatusCode> {
    let (key, value) = match change {
        Change::Theme(theme) => (
            "theme",
            match theme {
                Theme::System => "system",
                Theme::Light => "light",
                Theme::Dark => "dark",
            },
        ),
        Change::Language(language) => (
            "language",
            match language {
                Language::TraditionalChinese => "zh-TW",
                Language::English => "en",
            },
        ),
    };
    store
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .execute(
            "INSERT INTO preferences VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2",
            [key, value],
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(StatusCode::NO_CONTENT)
}
