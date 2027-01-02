use super::api::*;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub order: String,
    pub key: String,
    pub event: String,
    pub amount: i64,
    pub currency: String,
    pub outcome: String,
    pub time: String,
}

pub fn simulate(app: &App, e: Event) -> Response {
    apply(app, e, false)
}
pub fn refund(app: &App, e: Event) -> Response {
    apply(app, e, true)
}
pub async fn refund_status(State(app): State<App>, Path(key): Path<String>) -> Response {
    let identity = app.authorize("checkout.refund_mock")?;
    if key.is_empty() || key.len() > 128 {
        return Err(error(StatusCode::BAD_REQUEST));
    }
    let internal = || error(StatusCode::INTERNAL_SERVER_ERROR);
    let db = app.db.lock().map_err(|_| internal())?;
    let state: String = db.query_row(
        "SELECT a.state FROM attempts a JOIN orders o ON o.id=a.order_id AND o.tenant_id=a.tenant_id
         WHERE a.tenant_id=?1 AND (?2 IS NULL OR o.owner_id=?2) AND a.request_key=?3 AND a.kind='refunded'",
        params![identity.tenant, identity.owner(), key],
        |row| row.get(0),
    ).optional().map_err(|_| internal())?.ok_or_else(|| error(StatusCode::NOT_FOUND))?;
    Ok(Json(json!({"state": state})))
}
#[cfg(feature = "postgres")]
#[path = "payment_postgres.rs"]
pub mod postgres;

type Attempt = (String, String, i64, String, String);
type Notification = (String, Option<String>, Option<String>);

fn conflict() -> Error {
    error(StatusCode::CONFLICT)
}

fn validate(e: &Event) -> Result<(), Error> {
    if e.amount <= 0
        || e.key.is_empty()
        || e.event.is_empty()
        || e.key.len() > 128
        || e.event.len() > 128
        || !matches!(e.outcome.as_str(), "success" | "unknown" | "failed")
    {
        return Err(conflict());
    }
    Ok(())
}

enum Decision {
    Apply,
    Replay(String),
    Late(String),
}

impl Decision {
    fn response(self, e: &Event) -> Response {
        match self {
            Self::Apply => Ok(Json(json!({"state":e.outcome,"duplicate":false}))),
            Self::Replay(state) | Self::Late(state) => Ok(Json(json!({"state":state,"duplicate":true}))),
        }
    }
}

struct Order {
    amount: i64,
    status: String,
    reserved: i64,
}

fn decide(e: &Event, kind: &str, order: Order, previous: Option<Attempt>, duplicate: Option<Notification>) -> Result<Decision, Error> {
    let refund = kind == "refunded";
    if e.amount != order.amount && (!refund || SPEC["payments"][0]["partial_refunds"] != true) {
        return Err(conflict());
    }
    // 舊通知沒有保存時間與結果，無法確認重送內容相同。
    if duplicate.as_ref().is_some_and(|(key, time, outcome)| {
        key != &e.key
            || time.as_deref() != Some(e.time.as_str())
            || outcome.as_deref() != Some(e.outcome.as_str())
    }) {
        return Err(conflict());
    }
    if let Some((old_order, old_kind, old_amount, currency, state)) = previous {
        if old_order != e.order || old_kind != kind || old_amount != e.amount || currency != e.currency {
            return Err(conflict());
        }
        if duplicate.is_some() {
            return Ok(Decision::Replay(state));
        }
        // 晚到通知仍須保存供重送比對，但不得改寫終態或帳務。
        if state != "unknown" {
            return Ok(Decision::Late(state));
        }
    } else if refund {
        if !matches!(order.status.as_str(), "paid" | "partially_refunded")
            || e.amount > order.amount - order.reserved {
            return Err(conflict());
        }
    } else if !matches!(order.status.as_str(), "pending" | "failed") {
        return Err(conflict());
    }
    Ok(Decision::Apply)
}

fn next_status(e: &Event, amount: i64, refunded: Option<i64>) -> &str {
    match refunded {
        Some(done) if done == amount => "refunded",
        Some(done) if done > 0 => "partially_refunded",
        Some(_) => "paid",
        None if e.outcome == "success" => "paid",
        None => &e.outcome,
    }
}

fn apply(app: &App, e: Event, refund: bool) -> Response {
    let identity = app.authorize(if refund {
        "checkout.refund_mock"
    } else {
        "checkout.simulate"
    })?;
    let bad = || error(StatusCode::CONFLICT);
    let sql = |_| error(StatusCode::INTERNAL_SERVER_ERROR);
    validate(&e)?;
    let tenant = &identity.tenant;
    let mut db = app.db.lock().map_err(|_| bad())?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    let (amount,status):(i64,String)=tx.query_row("SELECT amount,status FROM orders WHERE id=?1 AND tenant_id=?2 AND (?3 IS NULL OR owner_id=?3) AND currency=?4 AND strftime('%Y-%m-%dT%H:%M:%SZ',?5,'+0 days')=?5",params![e.order,tenant,identity.owner(),e.currency,e.time],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|bad())?;
    let kind = if refund { "refunded" } else { "captured" };
    let previous:Option<Attempt>=tx.query_row("SELECT order_id,kind,amount,currency,state FROM attempts WHERE tenant_id=? AND request_key=?",params![tenant,e.key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(sql)?;
    let duplicate: Option<Notification> = tx
        .query_row(
            "SELECT request_key,occurred_at,outcome FROM notifications WHERE tenant_id=? AND event=?",
            params![tenant, e.event],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(sql)?;
    let reserved = if refund && previous.is_none() { tx.query_row("SELECT coalesce(sum(amount),0) FROM attempts WHERE tenant_id=? AND order_id=? AND kind='refunded' AND state IN ('success','unknown')",params![tenant,e.order],|r|r.get(0)).map_err(sql)? } else { 0 };
    let decision = decide(&e, kind, Order { amount, status, reserved }, previous, duplicate)?;
    let save_notification = || {
        tx.execute(
            "INSERT INTO notifications(tenant_id,event,request_key,occurred_at,outcome) VALUES(?,?,?,?,?)",
            params![tenant, e.event, e.key, e.time, e.outcome],
        ).map_err(sql)
    };
    if !matches!(decision, Decision::Apply) {
        if matches!(decision, Decision::Late(_)) {
            save_notification()?;
            tx.commit().map_err(sql)?;
        }
        return decision.response(&e);
    }
    tx.execute("INSERT INTO attempts VALUES(?,?,?,?,?,?,?) ON CONFLICT(tenant_id,request_key) DO UPDATE SET state=excluded.state",params![tenant,e.key,e.order,kind,e.amount,e.currency,e.outcome]).map_err(sql)?;
    save_notification()?;
    let refunded = if refund {
        let done:i64=tx.query_row("SELECT coalesce(sum(amount),0) FROM attempts WHERE tenant_id=? AND order_id=? AND kind='refunded' AND state='success'",params![tenant,e.order],|r|r.get(0)).map_err(sql)?;
        Some(done)
    } else { None };
    let next = next_status(&e, amount, refunded);
    tx.execute(
        "UPDATE orders SET status=? WHERE tenant_id=? AND id=?",
        params![next, tenant, e.order],
    )
    .map_err(sql)?;
    if e.outcome == "success" {
        tx.execute(
            "INSERT INTO ledger VALUES(?,?,?,?,?,?,?)",
            params![tenant, e.order, e.key, kind, e.amount, e.currency, e.time],
        )
        .map_err(sql)?;
    }
    tx.commit().map_err(sql)?;
    decision.response(&e)
}
