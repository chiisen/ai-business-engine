mod generate;
use business_engine::{SCHEMA, parse, validate};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const FILE: &str = "project.json";

fn save(root: &Path, v: &Value, new: bool) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer_pretty(&mut temp, v)?;
    writeln!(temp)?;
    temp.as_file().sync_all()?;
    if new {
        temp.persist_noclobber(root.join(FILE))?;
    } else {
        temp.persist(root.join(FILE))?;
    }
    Ok(())
}

fn init(root: &Path) -> Result<Value> {
    let mut spec = parse(include_str!("../examples/payment-demo.json"))?;
    if root != Path::new(".") {
        let name = root.to_str().ok_or("invalid name")?;
        spec["project"] = json!(name);
        validate(&spec)?;
        if !root.exists() {
            fs::create_dir(root)?;
        }
    }
    if !root.symlink_metadata()?.is_dir() || root.read_dir()?.next().is_some() {
        return Err("expected an empty project directory".into());
    }
    save(root, &spec, true)?;
    Ok(spec)
}

fn read() -> Result<Value> {
    if !fs::symlink_metadata(FILE)?.is_file() {
        return Err("expected regular project.json".into());
    }
    Ok(parse(&fs::read_to_string(FILE)?)?)
}

fn tools() -> Vec<Value> {
    let mut list = vec![];
    for (name, description) in [
        ("preview_diff", "Preview generated file changes"),
        ("generate_code", "Apply reviewed revision"),
        ("init_project", "Initialize an empty working directory"),
        ("get_summary", "Read current project specification"),
        ("list_blocks", "List supported blocks"),
        ("get_schema", "Read the project JSON Schema"),
        ("validate", "Check the project or a proposed specification"),
        (
            "apply_changes",
            "Replace existing values by JSON Pointer in one batch. Defaults to dry run.",
        ),
    ] {
        let input = match name {
            "generate_code" => {
                json!({"type":"object","properties":{"revision":{"type":"string"}},"required":["revision"],"additionalProperties":false})
            }
            "apply_changes" => {
                json!({"type":"object","properties":{"dry_run":{"type":"boolean"},"changes":{"type":"array","minItems":1,"items":{"type":"object","properties":{"path":{"type":"string","pattern":"^/"},"value":{}},"required":["path","value"],"additionalProperties":false}}},"required":["changes"],"additionalProperties":false})
            }
            "validate" => {
                json!({"type":"object","properties":{"spec":{"type":"object"}},"additionalProperties":false})
            }
            _ => json!({"type":"object","additionalProperties":false}),
        };
        list.push(json!({"name":name,"description":description,"inputSchema":input}));
    }
    list
}
fn call(name: &str, args: &Value) -> Result<Value> {
    let tool = tools()
        .into_iter()
        .find(|t| t["name"] == name)
        .ok_or("unknown tool")?;
    if !jsonschema::validator_for(&tool["inputSchema"])?.is_valid(args) {
        return Err("invalid arguments".into());
    }
    match name {
        "preview_diff" => generate::run(None),
        "generate_code" => generate::run(args["revision"].as_str()),
        "init_project" => init(Path::new(".")),
        "get_summary" => read(),
        "get_schema" => Ok(serde_json::from_str(SCHEMA)?),
        "list_blocks" => Ok(json!([
            "entities",
            "payments",
            "roles",
            "reports",
            "pages",
            "runtime_mcp",
            "seed"
        ])),
        "validate" => {
            if let Some(v) = args.get("spec") {
                validate(v)?
            } else {
                read()?;
            }
            Ok(json!({"valid":true}))
        }
        "apply_changes" => {
            let mut spec = read()?;
            let mut paths = vec![];
            for change in args["changes"].as_array().unwrap() {
                let path = change["path"].as_str().unwrap();
                *spec.pointer_mut(path).ok_or("unknown JSON pointer")? = change["value"].clone();
                paths.push(path);
            }
            validate(&spec)?;
            let write = args["dry_run"] == false;
            if write {
                save(Path::new("."), &spec, false)?;
            }
            Ok(json!({"written":write,"paths":paths,"spec":spec}))
        }
        _ => Err("unknown tool".into()),
    }
}

fn serve() -> Result<()> {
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
                    json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"business-engine","version":env!("CARGO_PKG_VERSION")}})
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
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, name] if cmd == "new" && name != "." => {
            init(Path::new(name))?;
            Ok(())
        }
        [cmd] if cmd == "mcp" => serve(),
        _ => Err("usage: business-engine new NAME | mcp".into()),
    }
}
