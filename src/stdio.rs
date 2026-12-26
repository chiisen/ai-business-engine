use serde_json::{Value, json};
use std::io::{self, BufRead};
pub fn serve(
    name: &str,
    tools: impl Fn() -> Vec<Value>,
    mut call: impl FnMut(&str, &Value) -> Result<Value, Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut initialized = false;
    let mut ready = false;
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?).unwrap_or(Value::Null);
        let method = request["method"].as_str().unwrap_or("");
        let mut reply = json!({"jsonrpc":"2.0","id":request["id"]});
        if request["jsonrpc"] != "2.0" || method.is_empty() {
            reply["error"] = json!({"code":-32600,"message":"Invalid request"});
        } else if request.get("id").is_none() {
            if initialized && method == "notifications/initialized" {
                ready = true
            }
            continue;
        } else {
            let params = &request["params"];
            reply["result"] = match method {
                "initialize" => {
                    initialized = true;
                    json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":name,"version":env!("CARGO_PKG_VERSION")}})
                }
                "ping" => json!({}),
                "tools/list" if ready => json!({"tools":tools()}),
                "tools/call" if ready => {
                    let outcome = call(
                        params["name"].as_str().unwrap_or(""),
                        params.get("arguments").unwrap_or(&json!({})),
                    );
                    let failed = outcome.is_err();
                    let text = match outcome {
                        Ok(v) => v.to_string(),
                        Err(e) => e.to_string(),
                    };
                    json!({"content":[{"type":"text","text":text}],"isError":failed})
                }
                _ => {
                    reply["error"] =
                        json!({"code":-32601,"message":"Unknown or unavailable method"});
                    println!("{reply}");
                    continue;
                }
            };
        }
        println!("{reply}");
    }
    Ok(())
}
