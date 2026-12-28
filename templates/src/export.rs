use super::{
    api::*,
    revenue::{Period, report},
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use rust_xlsxwriter::Workbook;
use std::fmt;

const MAX_EXPORT_DAYS: usize = 3_660;
pub const DAY_LIMIT_REASON: &str = "revenue_export_day_limit";

#[derive(Debug)]
pub struct ExportDayLimit;

impl fmt::Display for ExportDayLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The report exceeds the export limit. Select a shorter date range.")
    }
}
impl std::error::Error for ExportDayLimit {}

fn csv(value: &str, number: bool) -> String {
    if number && value.parse::<i64>().is_ok() {
        return value.into();
    }
    let prefix = if value.trim_start().starts_with(['=', '+', '-', '@'])
        || value.starts_with(['\t', '\r', '\n'])
    {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", value.replace('"', "\"\""))
}
fn encode(rows: &[Vec<String>], format: &str) -> Result<Vec<u8>, rust_xlsxwriter::XlsxError> {
    if format == "csv" {
        let mut out = String::from("\u{feff}");
        for (i, row) in rows.iter().enumerate() {
            out += &row
                .iter()
                .enumerate()
                .map(|(j, v)| csv(v, i > 0 && (1..=3).contains(&j)))
                .collect::<Vec<_>>()
                .join(",");
            out += "\r\n";
        }
        return Ok(out.into_bytes());
    }
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    for (i, row) in rows.iter().enumerate() {
        for (j, value) in row.iter().enumerate() {
            if i > 0
                && (1..=3).contains(&j)
                && let Ok(n) = value.parse::<i64>()
                && n.unsigned_abs() < 1_000_000_000_000_000
            {
                sheet.write_number(i as u32, j as u16, n as f64)?;
            } else {
                sheet.write_string(i as u32, j as u16, value)?;
            }
        }
    }
    book.save_to_buffer()
}

pub fn file(app: &App, format: &str, period: Period) -> Result<Vec<u8>, Error> {
    let id = app.authorize("revenue.export")?;
    if !matches!(format, "csv" | "xlsx")
        || !SPEC["reports"].as_array().unwrap().iter().any(|r| {
            r["id"] == "revenue"
                && r["export"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == format))
        })
    {
        return Err(error(StatusCode::FORBIDDEN));
    }
    let label = format!("{} / {}", period.start, period.end);
    let data = report(app, period)?.0;
    let days = data["days"].as_array().unwrap();
    if days.len() > MAX_EXPORT_DAYS {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            axum::Json(serde_json::json!({"error":413,"reason":DAY_LIMIT_REASON})),
        ));
    }
    let mut rows = vec![
        [
            "日期",
            "實收",
            "退款",
            "淨收款",
            "幣別",
            "時區",
            "期間（迄日不含）",
        ]
        .map(String::from)
        .to_vec(),
    ];
    for day in days {
        rows.push(vec![
            day["day"].as_str().unwrap().into(),
            day["captured"].to_string(),
            day["refunded"].to_string(),
            day["net"].to_string(),
            "TWD".into(),
            "Asia/Taipei".into(),
            label.clone(),
        ]);
    }
    let failed = || error(StatusCode::INTERNAL_SERVER_ERROR);
    let bytes = encode(&rows, format).map_err(|_| failed())?;
    let db = app.db.lock().map_err(|_| failed())?;
    db.execute(
        "INSERT INTO export_audit(actor,tenant_id,report,format,rows) VALUES(?,?,'revenue',?,?)",
        rusqlite::params![id.user, id.tenant, format, days.len() as i64],
    )
    .map_err(|_| failed())?;
    Ok(bytes)
}
pub async fn download(
    State(app): State<App>,
    Path(format): Path<String>,
    Query(period): Query<Period>,
) -> Result<impl IntoResponse, Error> {
    let bytes = file(&app, &format, period)?;
    let mime = if format == "csv" {
        "text/csv; charset=utf-8"
    } else {
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    };
    Ok((
        [
            ("content-type", mime.to_owned()),
            (
                "content-disposition",
                format!("attachment; filename=revenue.{format}"),
            ),
        ],
        bytes,
    ))
}
#[test]
fn escaping() {
    assert_eq!(csv("中文,\"\n", false), "\"中文,\"\"\n\"");
    assert_eq!(csv(" =A1", false), "\"' =A1\"");
    assert_eq!(csv("-300", true), "-300");
}
