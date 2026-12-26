use super::api::*;
use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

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
    let mut days = vec![];
    let mut total = 0i64;
    for row in rows {
        let (day, captured, refunded) = row.map_err(internal)?;
        let net = captured - refunded;
        total = total.checked_add(net).ok_or_else(invalid)?;
        if captured > 9007199254740991
            || refunded > 9007199254740991
            || total.unsigned_abs() > 9007199254740991
        {
            return Err(invalid());
        }
        days.push(json!({"day":day,"captured":captured,"refunded":refunded,"net":net}));
    }
    Ok(Json(json!({"days":days,"net":total,"currency":"TWD"})))
}
