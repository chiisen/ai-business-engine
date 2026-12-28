use payment_demo::{
    analytics,
    api::{App, list_orders},
    export::ExportDayLimit,
    revenue::{query_error, report},
};
use serde_json::json;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn serve(app: &App) -> Result<()> {
    let tools = || {
        let mut tools = vec![];
        if app.runtime("orders.list").is_ok() {
            tools.push(json!({"name":"list_orders","inputSchema":{"type":"object","properties":{"page":{"type":"integer","minimum":1},"q":{"type":"string"},"id":{"type":"string"}},"additionalProperties":false}}))
        }
        if app.runtime("revenue.read").is_ok() {
            tools.push(json!({"name":"get_revenue_report","inputSchema":{"type":"object","properties":{"start":{"type":"string"},"end":{"type":"string"}},"required":["start","end"],"additionalProperties":false}}))
        }
        tools.extend(analytics::tools(app));
        tools
    };
    super::stdio::serve("payment-demo", tools, |name, args| {
        if !tools().iter().any(|t| t["name"] == name) {
            return Err("forbidden".into());
        }
        let result = match name {
            "list_orders" => list_orders(
                app,
                serde_json::from_value(args.clone()).map_err(|_| "invalid filter")?,
            ),
            "get_revenue_report" => report(
                app,
                serde_json::from_value(args.clone()).map_err(|_| "invalid period")?,
            ),
            _ => {
                return analytics::call(app, name, args).map_err(|error| {
                    // 分析工具的內部錯誤可能含資料庫資訊，僅公開固定的匯出上限提示。
                    if error.is::<ExportDayLimit>() {
                        error
                    } else {
                        "query rejected".into()
                    }
                });
            }
        };
        Ok(result
            .map_err(|error| query_error(error, "query failed"))?
            .0)
    })
}
