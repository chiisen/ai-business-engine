use crate::api::{App, Response, SPEC, error};
use axum::{Json, http::StatusCode};
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ReportQuery {
    pub at: Option<String>,
    pub group: Option<String>,
}

pub fn query_report(app: &App, name: &str, query: ReportQuery) -> Response {
    let report = SPEC["reports"]
        .as_array()
        .unwrap()
        .iter()
        .find(|report| report["id"] == name)
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "unknown report"))?;
    let source = report["source"].as_str().unwrap();
    app.authorize(&format!("{name}.read"))?;
    let identity = app.authorize(source)?;
    // 表名與欄名只來自生成前已核對的規格，請求不得指定查詢欄位。
    let entity = source.strip_suffix(".list").unwrap();
    let dimension = report["group_by"].as_str().unwrap();
    let filter = &report["filter"];
    let field = filter["field"].as_str().unwrap();
    let db = app
        .db
        .lock()
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "lock failed"))?;
    let db_error = |_| error(StatusCode::INTERNAL_SERVER_ERROR, "report query failed");
    let predicate = if let Some(limit) = filter["lte_field"].as_str() {
        if query.at.is_some() {
            return Err(error(StatusCode::BAD_REQUEST, "unexpected cutoff"));
        }
        format!("\"{field}\" <= \"{limit}\"")
    } else {
        let valid: bool = db
            .query_row(
                "SELECT coalesce(strftime('%Y-%m-%dT%H:%M:%SZ', ?1, '+0 seconds') = ?1, 0)",
                [&query.at],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if !valid {
            return Err(error(StatusCode::BAD_REQUEST, "expected UTC cutoff"));
        }
        format!("julianday(\"{field}\") <= julianday(?3)")
    };
    // 先限縮可見資料，再彙總，避免群組或總數洩漏其他負責人的紀錄。
    let sql = format!(
        "SELECT \"{dimension}\", count(*) FROM \"{entity}\"
         WHERE tenant_id = ?1 AND (?2 IS NULL OR owner_id = ?2) AND {predicate}
         AND (?4 IS NULL OR \"{dimension}\" = ?4)
         GROUP BY \"{dimension}\" ORDER BY \"{dimension}\""
    );
    let mut stmt = db.prepare(&sql).map_err(db_error)?;
    let mut rows = stmt
        .query(params![
            identity.tenant,
            identity.owner(),
            query.at,
            query.group
        ])
        .map_err(db_error)?;
    let mut groups = Vec::new();
    let mut count = 0_i64;
    while let Some(row) = rows.next().map_err(db_error)? {
        let key: Option<String> = row.get(0).map_err(db_error)?;
        let size: i64 = row.get(1).map_err(db_error)?;
        count += size;
        groups.push(json!({"key":key, "count":size}));
    }
    Ok(Json(json!({"count":count, "groups":groups})))
}
