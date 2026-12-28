use super::{
    api::{App, Filter, SPEC, list_orders},
    export,
    revenue::{Period, report},
};
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn tools(app: &App) -> Vec<Value> {
    let mut list = vec![];
    let Some(enabled) = SPEC["runtime_mcp"]["tools"].as_array() else {
        return list;
    };
    for name in enabled.iter().filter_map(Value::as_str) {
        let base = if matches!(name, "get_order" | "request_refund") {
            "orders.list"
        } else {
            "revenue.read"
        };
        let Ok(id) = app.runtime(base) else { continue };
        if name == "request_refund" && !id.allows("checkout.request_refund") {
            continue;
        }
        if name == "export_report" && !id.allows("revenue.export") {
            continue;
        }
        let period = json!({"type":"object","properties":{"start":{"type":"string"},"end":{"type":"string"}},"required":["start","end"],"additionalProperties":false});
        let input = match name {
            "request_refund" => {
                json!({"type":"object","properties":{"order":{"type":"string"},"request_key":{"type":"string"},"amount":{"type":"integer","minimum":1},"currency":{"const":"TWD"}},"required":["order","request_key","amount","currency"],"additionalProperties":false})
            }
            "get_order" => {
                json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false})
            }
            "compare_periods" => {
                json!({"type":"object","properties":{"current":period,"previous":period},"required":["current","previous"],"additionalProperties":false})
            }
            "export_report" => {
                json!({"type":"object","properties":{"period":period,"format":{"enum":["csv","xlsx"]}},"required":["period","format"],"additionalProperties":false})
            }
            "get_dashboard" | "get_reconciliation_report" => period,
            "get_payment_statistics" | "list_failed_payments" => {
                json!({"type":"object","additionalProperties":false})
            }
            _ => continue,
        };
        list.push(json!({"name":name,"inputSchema":input}));
    }
    list
}
fn period(v: &Value) -> Result<Period> {
    Ok(serde_json::from_value(v.clone()).map_err(|_| "invalid period")?)
}
pub fn call(app: &App, name: &str, args: &Value) -> Result<Value> {
    let definition = tools(app)
        .into_iter()
        .find(|t| t["name"] == name)
        .ok_or("not authorized")?;
    let properties = &definition["inputSchema"]["properties"];
    if args
        .as_object()
        .is_none_or(|o| o.keys().any(|k| properties.get(k).is_none()))
    {
        return Err("invalid arguments".into());
    }
    let denied = |_| "query rejected";
    let summary = |v: &Value| -> Result<Value> { Ok(report(app, period(v)?).map_err(denied)?.0) };
    match name {
        "request_refund" => super::approval::request(app, args),
        "get_order" => {
            let key = args["id"].as_str().ok_or("missing order")?;
            let mut order = list_orders(
                app,
                Filter {
                    id: Some(key.into()),
                    ..Default::default()
                },
            )
            .map_err(denied)?
            .0["orders"][0]
                .clone();
            if order.is_null() {
                return Err("not found".into());
            }
            order["id"] = json!(format!(
                "****{}",
                key.chars()
                    .skip(key.chars().count().saturating_sub(4))
                    .collect::<String>()
            ));
            Ok(order)
        }
        "get_dashboard" => summary(args),
        "compare_periods" => {
            let current = summary(&args["current"])?["net"].as_i64().unwrap();
            let previous = summary(&args["previous"])?["net"].as_i64().unwrap();
            Ok(
                json!({"current":current,"previous":previous,"growth":(previous!=0).then(||(current-previous) as f64/previous.abs() as f64)}),
            )
        }
        "export_report" => {
            let format = args["format"].as_str().ok_or("missing format")?;
            let data = export::file(app, format, period(&args["period"])?).map_err(
                |(_, axum::Json(body))| -> Box<dyn std::error::Error> {
                    if body["reason"] == export::DAY_LIMIT_REASON {
                        export::ExportDayLimit.into()
                    } else {
                        "query rejected".into()
                    }
                },
            )?;
            Ok(json!({"format":format,"bytes":data}))
        }
        "get_payment_statistics" | "list_failed_payments" | "get_reconciliation_report" => {
            let id = app.runtime("revenue.read").map_err(denied)?;
            let mut window = None;
            if name == "get_reconciliation_report" {
                summary(args)?;
                window = Some(period(args)?);
            }
            let db = app.db.lock().map_err(|_| "busy")?;
            let scope = " FROM attempts a JOIN orders o ON o.id=a.order_id AND o.tenant_id=a.tenant_id WHERE a.tenant_id=?1 AND (?2 IS NULL OR o.owner_id=?2)";
            if let Some(p) = window {
                let mismatch:i64=db.query_row("SELECT count(*) FROM ledger l JOIN orders o ON l.order_id=o.id AND l.tenant_id=o.tenant_id LEFT JOIN attempts a ON l.transaction_id=a.request_key AND l.tenant_id=a.tenant_id WHERE l.tenant_id=?1 AND (?2 IS NULL OR o.owner_id=?2) AND date(l.occurred_at,'+8 hours')>=?3 AND date(l.occurred_at,'+8 hours')<?4 AND (a.state IS NOT 'success' OR a.amount<>l.amount OR a.currency<>l.currency OR a.order_id<>l.order_id OR a.kind<>l.kind)",rusqlite::params![id.tenant,id.owner(),p.start,p.end],|r|r.get(0))?;
                return Ok(json!({"source":"mock","mismatches":mismatch}));
            }
            if name == "list_failed_payments" {
                let mut stmt=db.prepare(&format!("SELECT substr(a.order_id,-4),a.kind,a.state,a.amount,a.currency {scope} AND a.state IN ('failed','unknown') ORDER BY a.rowid DESC LIMIT 101"))?;
                let mut rows=stmt.query_map(rusqlite::params![id.tenant,id.owner()],|r|Ok(json!({"order":format!("****{}",r.get::<_,String>(0)?),"kind":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,"amount":r.get::<_,i64>(3)?,"currency":r.get::<_,String>(4)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
                let more = rows.len() > 100;
                rows.truncate(100);
                return Ok(json!({"attempts":rows,"more":more}));
            }
            let mut stmt = db.prepare(&format!(
                "SELECT a.kind,a.state,count(*) {scope} GROUP BY a.kind,a.state ORDER BY 1,2"
            ))?;
            let mut rows = vec![];
            for row in stmt.query_map(rusqlite::params![id.tenant, id.owner()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })? {
                let (kind, state, count) = row?;
                if name == "get_payment_statistics" || state != "success" {
                    rows.push(json!({"kind":kind,"state":state,"count":count}))
                }
            }
            Ok(json!({"provider":"mock","groups":rows}))
        }
        _ => Err("unsupported operation".into()),
    }
}
