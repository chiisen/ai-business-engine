use crate::api::{App, Error, Identity, Response, SPEC, error};
use axum::{Json, http::StatusCode};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::json;

pub fn enabled(rule: &str) -> bool {
    SPEC["rules"]
        .as_array()
        .is_some_and(|rules| rules.iter().any(|r| r == rule))
}

// 每個成品連線從已驗證的規格安裝固定規則。規格不能注入 SQL。
pub fn install(db: &Connection) -> rusqlite::Result<()> {
    if enabled("booking_slots") {
        for event in ["INSERT", "UPDATE"] {
            db.execute_batch(&format!(
                "CREATE TEMP TRIGGER booking_{event} BEFORE {event} ON bookings BEGIN
                   SELECT RAISE(ABORT,'invalid booking') WHERE NEW.start_at >= NEW.end_at
                      OR NEW.status NOT IN ('booked','cancelled');
                   SELECT RAISE(ABORT,'slot conflict') WHERE NEW.status='booked' AND EXISTS(
                      SELECT 1 FROM bookings WHERE tenant_id=NEW.tenant_id
                      AND resource_id=NEW.resource_id AND id<>NEW.id AND status='booked'
                      AND start_at<NEW.end_at AND end_at>NEW.start_at);
                 END;"
            ))?;
        }
    }
    if enabled("stock_movements") {
        // 異動列與餘額在同一 SQL 陳述式內完成，唯一鍵或庫存不足都不能留下半筆異動。
        db.execute_batch(
            "CREATE TEMP TRIGGER stock_balance AFTER INSERT ON stock_movements BEGIN
               SELECT RAISE(ABORT,'invalid movement') WHERE NEW.direction NOT IN ('in','out') OR NEW.quantity<=0;
               UPDATE products SET stock=stock+CASE NEW.direction WHEN 'in' THEN NEW.quantity ELSE -NEW.quantity END
                 WHERE tenant_id=NEW.tenant_id AND id=NEW.product_id AND (NEW.direction='in' OR stock>=NEW.quantity);
               SELECT RAISE(ABORT,'insufficient stock') WHERE changes()<>1;
             END;
             CREATE TEMP TRIGGER stock_range BEFORE INSERT ON products WHEN NEW.stock<0 OR NEW.low_stock_threshold<0
               BEGIN SELECT RAISE(ABORT,'invalid stock'); END;
             CREATE TEMP TRIGGER threshold_range BEFORE UPDATE ON products WHEN NEW.low_stock_threshold<0
               BEGIN SELECT RAISE(ABORT,'invalid threshold'); END;
             CREATE TEMP TRIGGER stock_movement_no_update BEFORE UPDATE ON stock_movements
               BEGIN SELECT RAISE(ABORT,'immutable movement'); END;
             CREATE TEMP TRIGGER stock_movement_no_delete BEFORE DELETE ON stock_movements
               BEGIN SELECT RAISE(ABORT,'immutable movement'); END;"
        )?;
    }
    if enabled("sales_posting") {
        // 採購草稿不能藉由通用更新繞過獨立審核與入庫流程。
        for table in ["purchase_orders", "sales_orders"] {
            db.execute_batch(&format!(
                "CREATE TEMP TRIGGER draft_{table} BEFORE INSERT ON {table}
                 WHEN NEW.status<>'draft' OR NEW.quantity<=0 BEGIN SELECT RAISE(ABORT,'expected draft'); END;"
            ))?;
        }
        db.execute_batch(
            "CREATE TEMP TRIGGER purchase_draft BEFORE UPDATE ON purchase_orders
               WHEN NEW.status<>'draft' OR OLD.status<>'draft' OR NEW.quantity<=0
               BEGIN SELECT RAISE(ABORT,'expected purchase draft'); END;
             CREATE TEMP TRIGGER sales_transition BEFORE UPDATE ON sales_orders BEGIN
               SELECT RAISE(ABORT,'invalid transition') WHERE NEW.quantity<=0 OR NOT (
                 (OLD.status='draft' AND NEW.status='draft') OR
                 (NEW.product_id=OLD.product_id AND NEW.quantity=OLD.quantity AND NEW.request_key=OLD.request_key
                  AND ((OLD.status='draft' AND NEW.status='confirmed') OR
                       (OLD.status='confirmed' AND NEW.status='reversed'))));
             END;
             CREATE TEMP TRIGGER sales_balance AFTER UPDATE OF status ON sales_orders
               WHEN NEW.status<>OLD.status BEGIN
               UPDATE products SET stock=stock+CASE NEW.status WHEN 'confirmed' THEN -NEW.quantity ELSE NEW.quantity END
                 WHERE id=NEW.product_id AND tenant_id=NEW.tenant_id AND (NEW.status='reversed' OR stock>=NEW.quantity);
               SELECT RAISE(ABORT,'insufficient stock') WHERE changes()<>1;
             END;"
        )?;
    }
    Ok(())
}

pub fn confirm_sales(app: &App, ids: Vec<String>) -> Response {
    let actor = app.authorize("sales_orders.update")?;
    if !enabled("sales_posting") || actor.owner().is_some() {
        return Err(error(StatusCode::FORBIDDEN, "forbidden"));
    }
    if ids.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "empty order"));
    }
    let busy = || error(StatusCode::INTERNAL_SERVER_ERROR, "database error");
    let mut db = app.db.lock().map_err(|_| busy())?;
    // 每筆明細的庫存由同一個觸發器核對。任何一筆不符都回滾整組確認。
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| busy())?;
    for id in &ids {
        let changed = tx.execute(
            "UPDATE sales_orders SET status='confirmed' WHERE tenant_id=?1 AND id=?2 AND status='draft'",
            params![actor.tenant,id],
        ).map_err(crate::api::map_db_err)?;
        if changed != 1 {
            return Err(error(StatusCode::CONFLICT, "order unavailable"));
        }
    }
    tx.commit().map_err(|_| busy())?;
    Ok(Json(json!({"confirmed":ids.len()})))
}

pub fn department(db: &Connection, actor: &Identity) -> Result<String, Error> {
    db.query_row(
        "SELECT department_id FROM employees WHERE tenant_id=?1 AND id=?2 AND status='active'",
        params![actor.tenant, actor.user],
        |row| row.get(0),
    )
    .optional()
    .map_err(crate::api::map_db_err)?
    .ok_or_else(|| error(StatusCode::FORBIDDEN, "employee mapping required"))
}
