use super::api::*;
use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_SAFE_AMOUNT: i64 = 9_007_199_254_740_991;
const AMOUNT_LIMIT_REASON: &str = "revenue_amount_limit";

fn amount_limit_error() -> Error {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":400,"reason":AMOUNT_LIMIT_REASON})),
    )
}

pub fn query_error((_, Json(body)): Error, fallback: &'static str) -> &'static str {
    if body["reason"] == AMOUNT_LIMIT_REASON {
        "Report amount exceeds the safe integer limit. Select a shorter period."
    } else {
        fallback
    }
}

#[derive(Default)]
pub struct RevenueReport {
    captured_total: i64,
    refunded_total: i64,
    days: Vec<Value>,
}

impl RevenueReport {
    pub fn push_day(&mut self, day: String, captured: i64, refunded: i64) -> Result<(), Error> {
        // 帳本的實收與退款各自累加。即使淨額為零，超界的期間合計仍會讓瀏覽器捨入。
        let captured_total = self
            .captured_total
            .checked_add(captured)
            .ok_or_else(amount_limit_error)?;
        let refunded_total = self
            .refunded_total
            .checked_add(refunded)
            .ok_or_else(amount_limit_error)?;
        if captured_total > MAX_SAFE_AMOUNT || refunded_total > MAX_SAFE_AMOUNT {
            return Err(amount_limit_error());
        }
        self.captured_total = captured_total;
        self.refunded_total = refunded_total;
        self.days.push(
            json!({"day":day,"captured":captured,"refunded":refunded,"net":captured-refunded}),
        );
        Ok(())
    }

    pub fn finish(self) -> Value {
        json!({"days":self.days,"net":self.captured_total-self.refunded_total,"currency":"TWD"})
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Period {
    pub start: String,
    pub end: String,
}
pub async fn get(State(app): State<App>, q: Result<Query<Period>, QueryRejection>) -> Response {
    report(&app, q.map_err(|_| error(StatusCode::BAD_REQUEST))?.0)
}
pub fn report(app: &App, p: Period) -> Response {
    let id = app.authorize("revenue.read")?;
    let invalid = || error(StatusCode::BAD_REQUEST);
    let internal = |_| error(StatusCode::INTERNAL_SERVER_ERROR);
    let db = app
        .db
        .lock()
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR))?;
    // Taiwan has observed UTC+08 without daylight saving since 1980.
    if p.start.as_str() < "1980-01-01"
        || p.start >= p.end
        || !db
            .query_row(
                "SELECT date(?1,'+0 days') IS ?1 AND date(?2,'+0 days') IS ?2",
                params![p.start, p.end],
                |r| r.get::<_, bool>(0),
            )
            .map_err(internal)?
    {
        return Err(invalid());
    }
    let mut stmt = db
        .prepare(
            "SELECT date(l.occurred_at,'+8 hours'),
 sum(CASE WHEN kind='captured' THEN l.amount ELSE 0 END),
 sum(CASE WHEN kind='refunded' THEN l.amount ELSE 0 END)
 FROM ledger l JOIN orders o ON o.id=l.order_id AND o.tenant_id=l.tenant_id
 WHERE l.tenant_id=?1 AND (?2 IS NULL OR o.owner_id=?2) AND l.currency='TWD'
 AND l.occurred_at>=strftime('%Y-%m-%dT%H:%M:%SZ',?3,'-8 hours')
 AND l.occurred_at<strftime('%Y-%m-%dT%H:%M:%SZ',?4,'-8 hours')
 GROUP BY 1 ORDER BY 1",
        )
        .map_err(internal)?;
    let rows = stmt
        .query_map(params![id.tenant, id.owner(), p.start, p.end], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(internal)?;
    let mut report = RevenueReport::default();
    for row in rows {
        let (day, captured, refunded) = row.map_err(internal)?;
        report.push_day(day, captured, refunded)?;
    }
    Ok(Json(report.finish()))
}
