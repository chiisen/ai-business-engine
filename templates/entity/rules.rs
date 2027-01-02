use crate::api::{App, Error, Identity, Response, SPEC, error};
use axum::{Json, http::StatusCode};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub struct Binding {
    pub table: &'static str,
    fields: &'static Value,
}

impl Binding {
    pub fn field(self, role: &'static str) -> &'static str {
        self.fields[role].as_str().unwrap_or(role)
    }
}

pub fn binding(kind: &str, role: &'static str) -> Option<Binding> {
    let rule = SPEC["rules"]
        .as_array()?
        .iter()
        .find(|r| *r == kind || r["kind"] == kind)?;
    let entity = &rule["entities"][role];
    Some(Binding {
        table: entity["id"].as_str().unwrap_or(role),
        fields: &entity["fields"],
    })
}

pub fn enabled(kind: &str) -> bool {
    SPEC["rules"]
        .as_array()
        .is_some_and(|rules| rules.iter().any(|r| r == kind || r["kind"] == kind))
}

// 識別字經規格白名單與實體定義核對，另以雙引號包住 SQL 保留字。
pub fn install(db: &Connection) -> rusqlite::Result<()> {
    if let Some(b) = binding("booking_slots", "bookings") {
        let bookings = b.table;
        let start_at = b.field("start_at");
        let end_at = b.field("end_at");
        let status = b.field("status");
        let resource_id = b.field("resource_id");
        for event in ["INSERT", "UPDATE"] {
            db.execute_batch(&format!(
                r#"CREATE TEMP TRIGGER booking_{event} BEFORE {event} ON "{bookings}" BEGIN
                   SELECT RAISE(ABORT,'invalid booking') WHERE NEW."{start_at}" >= NEW."{end_at}"
                      OR NEW."{status}" NOT IN ('booked','cancelled');
                   SELECT RAISE(ABORT,'slot conflict') WHERE NEW."{status}"='booked' AND EXISTS(
                      SELECT 1 FROM "{bookings}" WHERE tenant_id=NEW.tenant_id
                      AND "{resource_id}"=NEW."{resource_id}" AND id<>NEW.id AND "{status}"='booked'
                      AND "{start_at}"<NEW."{end_at}" AND "{end_at}">NEW."{start_at}");
                 END;"#
            ))?;
        }
    }
    if let Some(m) = binding("stock_movements", "stock_movements") {
        let p = binding("stock_movements", "products").unwrap();
        let products = p.table;
        let stock = p.field("stock");
        let low_stock_threshold = p.field("low_stock_threshold");
        let stock_movements = m.table;
        let quantity = m.field("quantity");
        let product_id = m.field("product_id");
        let direction = m.field("direction");
        // 異動列與餘額在同一 SQL 陳述式內完成，唯一鍵或庫存不足都不能留下半筆異動。
        db.execute_batch(&format!(
            r#"CREATE TEMP TRIGGER stock_balance AFTER INSERT ON "{stock_movements}" BEGIN
               SELECT RAISE(ABORT,'invalid movement') WHERE NEW."{direction}" NOT IN ('in','out') OR NEW."{quantity}"<=0;
               UPDATE "{products}" SET "{stock}"="{stock}"+CASE NEW."{direction}" WHEN 'in' THEN NEW."{quantity}" ELSE -NEW."{quantity}" END
                 WHERE tenant_id=NEW.tenant_id AND id=NEW."{product_id}" AND (NEW."{direction}"='in' OR "{stock}">=NEW."{quantity}");
               SELECT RAISE(ABORT,'insufficient stock') WHERE changes()<>1;
             END;
             CREATE TEMP TRIGGER stock_range BEFORE INSERT ON "{products}" WHEN NEW."{stock}"<0 OR NEW."{low_stock_threshold}"<0
               BEGIN SELECT RAISE(ABORT,'invalid stock'); END;
             CREATE TEMP TRIGGER threshold_range BEFORE UPDATE ON "{products}" WHEN NEW."{low_stock_threshold}"<0
               BEGIN SELECT RAISE(ABORT,'invalid threshold'); END;
             CREATE TEMP TRIGGER stock_movement_no_update BEFORE UPDATE ON "{stock_movements}"
               BEGIN SELECT RAISE(ABORT,'immutable movement'); END;
             CREATE TEMP TRIGGER stock_movement_no_delete BEFORE DELETE ON "{stock_movements}"
               BEGIN SELECT RAISE(ABORT,'immutable movement'); END;"#
        ))?;
    }
    if let Some(sale) = binding("sales_posting", "sales_orders") {
        let purchase = binding("sales_posting", "purchase_orders").unwrap();
        let product = binding("sales_posting", "products").unwrap();
        for (role, order) in [("purchase", purchase), ("sales", sale)] {
            let table = order.table;
            let status = order.field("status");
            let quantity = order.field("quantity");
            db.execute_batch(&format!(
                r#"CREATE TEMP TRIGGER draft_{role} BEFORE INSERT ON "{table}"
                 WHEN NEW."{status}"<>'draft' OR NEW."{quantity}"<=0 BEGIN SELECT RAISE(ABORT,'expected draft'); END;"#
            ))?;
        }
        // 採購草稿不能藉由通用更新繞過獨立審核與入庫流程。
        let purchase_orders = purchase.table;
        let purchase_status = purchase.field("status");
        let purchase_quantity = purchase.field("quantity");
        let sales_orders = sale.table;
        let status = sale.field("status");
        let quantity = sale.field("quantity");
        let product_id = sale.field("product_id");
        let request_key = sale.field("request_key");
        let products = product.table;
        let stock = product.field("stock");
        db.execute_batch(&format!(
            r#"CREATE TEMP TRIGGER purchase_draft BEFORE UPDATE ON "{purchase_orders}"
               WHEN NEW."{purchase_status}"<>'draft' OR OLD."{purchase_status}"<>'draft' OR NEW."{purchase_quantity}"<=0
               BEGIN SELECT RAISE(ABORT,'expected purchase draft'); END;
             CREATE TEMP TRIGGER sales_transition BEFORE UPDATE ON "{sales_orders}" BEGIN
               SELECT RAISE(ABORT,'invalid transition') WHERE NEW."{quantity}"<=0 OR NOT (
                 (OLD."{status}"='draft' AND NEW."{status}"='draft') OR
                 (NEW."{product_id}"=OLD."{product_id}" AND NEW."{quantity}"=OLD."{quantity}" AND NEW."{request_key}"=OLD."{request_key}"
                  AND ((OLD."{status}"='draft' AND NEW."{status}"='confirmed') OR
                       (OLD."{status}"='confirmed' AND NEW."{status}"='reversed'))));
             END;
             CREATE TEMP TRIGGER sales_balance AFTER UPDATE OF "{status}" ON "{sales_orders}"
               WHEN NEW."{status}"<>OLD."{status}" BEGIN
               UPDATE "{products}" SET "{stock}"="{stock}"+CASE NEW."{status}" WHEN 'confirmed' THEN -NEW."{quantity}" ELSE NEW."{quantity}" END
                 WHERE id=NEW."{product_id}" AND tenant_id=NEW.tenant_id AND (NEW."{status}"='reversed' OR "{stock}">=NEW."{quantity}");
               SELECT RAISE(ABORT,'insufficient stock') WHERE changes()<>1;
             END;"#
        ))?;
    }
    Ok(())
}

pub fn confirm_sales(app: &App, ids: Vec<String>) -> Response {
    let sale = binding("sales_posting", "sales_orders")
        .ok_or_else(|| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let table = sale.table;
    let status = sale.field("status");
    let actor = app.authorize(&format!("{table}.update"))?;
    if actor.owner().is_some() {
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
    let sql = format!(
        r#"UPDATE "{table}" SET "{status}"='confirmed' WHERE tenant_id=?1 AND id=?2 AND "{status}"='draft'"#
    );
    for id in &ids {
        let changed = tx
            .execute(&sql, params![actor.tenant, id])
            .map_err(crate::api::map_db_err)?;
        if changed != 1 {
            return Err(error(StatusCode::CONFLICT, "order unavailable"));
        }
    }
    tx.commit().map_err(|_| busy())?;
    Ok(Json(json!({"confirmed":ids.len()})))
}

pub fn department(db: &Connection, actor: &Identity) -> Result<String, Error> {
    let employee = binding("staff_directory", "employees")
        .ok_or_else(|| error(StatusCode::FORBIDDEN, "forbidden"))?;
    let table = employee.table;
    let department = employee.field("department_id");
    let status = employee.field("status");
    db.query_row(
        &format!(r#"SELECT "{department}" FROM "{table}" WHERE tenant_id=?1 AND id=?2 AND "{status}"='active'"#),
        params![actor.tenant, actor.user],
        |row| row.get(0),
    )
    .optional()
    .map_err(crate::api::map_db_err)?
    .ok_or_else(|| error(StatusCode::FORBIDDEN, "employee mapping required"))
}
