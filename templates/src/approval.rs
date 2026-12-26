use super::api::App;
use rusqlite::params;
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn request(app: &App, args: &Value) -> Result<Value> {
    let id = app
        .authorize("checkout.request_refund")
        .map_err(|_| "forbidden")?;
    let key = args["request_key"]
        .as_str()
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 100
                && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        .ok_or("invalid request")?;
    let amount = args["amount"]
        .as_i64()
        .filter(|n| *n > 0)
        .ok_or("invalid amount")?;
    let order = args["order"].as_str().ok_or("missing order")?;
    let currency = args["currency"].as_str().ok_or("missing currency")?;
    let mut db = app.db.lock().map_err(|_| "busy")?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO refund_requests(tenant_id,request_key,transaction_id,amount,currency,applicant,expires,status)
 SELECT a.tenant_id,?1,a.request_key,?2,a.currency,?3,unixepoch()+900,'pending' FROM attempts a
 JOIN orders o ON o.tenant_id=a.tenant_id AND o.id=a.order_id
 WHERE a.tenant_id=?4 AND a.order_id=?5 AND a.state='success' AND a.kind='captured' AND a.currency=?6
 AND (?7 IS NULL OR o.owner_id=?7) AND o.status IN ('paid','partially_refunded')
 AND a.amount>=?2+(SELECT coalesce(sum(amount),0) FROM attempts WHERE tenant_id=?4 AND order_id=?5 AND kind='refunded' AND state IN ('unknown','success'))
 ON CONFLICT DO NOTHING",params![key,amount,id.user,id.tenant,order,currency,id.owner()])?;
    tx.execute("UPDATE refund_requests SET status='expired' WHERE tenant_id=? AND request_key=? AND status IN ('pending','approved') AND expires<=unixepoch()",params![id.tenant,key])?;
    let status:String=tx.query_row("SELECT r.status FROM refund_requests r JOIN attempts a ON r.tenant_id=a.tenant_id AND r.transaction_id=a.request_key WHERE r.tenant_id=? AND r.request_key=? AND r.amount=? AND r.currency=? AND r.applicant=? AND a.order_id=?",params![id.tenant,key,amount,currency,id.user,order],|r|r.get(0))?;
    tx.commit()?;
    Ok(json!({"request_key":key,"status":status}))
}
pub fn review(app: &App, key: &str, approve: bool) -> Result<String> {
    let id = app.authorize("checkout.review").map_err(|_| "forbidden")?;
    let db = app.db.lock().map_err(|_| "busy")?;
    let status=db.query_row("UPDATE refund_requests SET reviewer=?1,status=CASE WHEN expires<=unixepoch() THEN 'expired' ELSE ?2 END
 WHERE tenant_id=?3 AND request_key=?4 AND applicant<>?1 AND status='pending' RETURNING status",
 params![id.user,if approve{"approved"}else{"rejected"},id.tenant,key],|r|r.get(0))?;
    Ok(status)
}
