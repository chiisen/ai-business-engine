mod generate;
mod platform;
mod stdio;
mod templates;
use business_engine::{SCHEMA, parse, validate};
use serde_json::{Value, json};
use std::{env, fs, io::Write, path::Path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const FILE: &str = "project.json";

fn save(root: &Path, v: &Value, new: bool) -> Result<()> {
    if !new {
        let before = read_at(root)?;
        let mut history = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(
            &mut history,
            &json!({"spec":before,"after":generate::hash(&v.to_string())}),
        )?;
        history.as_file().sync_all()?;
        history.persist(root.join(".undo.json"))?;
    }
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

fn init_from_template(root: &Path, name: &str, template_id: &str) -> Result<Value> {
    let (_tpl, mut spec) = templates::find(template_id)?;
    spec["project"] = json!(name);
    validate(&spec)?;
    if !root.exists() {
        fs::create_dir(root)?;
    }
    if !root.symlink_metadata()?.is_dir() || root.read_dir()?.next().is_some() {
        return Err("expected an empty project directory".into());
    }
    save(root, &spec, true)?;
    Ok(spec)
}

fn init_spec(root: &Path, name: &str) -> Result<Value> {
    init_from_template(root, name, "payment-demo")
}

fn init(root: &Path) -> Result<Value> {
    if root == Path::new(".") {
        let spec = parse(include_str!("../examples/payment-demo.json"))?;
        if !root.symlink_metadata()?.is_dir() || root.read_dir()?.next().is_some() {
            return Err("expected an empty project directory".into());
        }
        save(root, &spec, true)?;
        return Ok(spec);
    }
    let name = root.to_str().ok_or("invalid name")?;
    init_spec(root, name)
}

fn read_at(root: &Path) -> Result<Value> {
    let path = root.join(FILE);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err("expected regular project.json".into());
    }
    Ok(parse(&fs::read_to_string(path)?)?)
}

fn read() -> Result<Value> {
    read_at(Path::new("."))
}

fn tools() -> Vec<Value> {
    let mut list = vec![];
    for (name, description) in [
        (
            "generate_seed",
            "Generate isolated SQLite seed data and report totals",
        ),
        (
            "launch_preview",
            "Launch isolated preview until this session ends",
        ),
        (
            "simulate_payment",
            "Run isolated mock payment and partial refund",
        ),
        (
            "verify_report",
            "Verify isolated TWD 900 month boundary case",
        ),
        ("run_tests", "Run built-in tests in a temporary project"),
        (
            "export_project",
            "Export validated source into a new export directory",
        ),
        (
            "find_references",
            "Find uses of a block, permission or field",
        ),
        ("diagnose", "Diagnose a proposed specification"),
        (
            "undo",
            "Restore the last saved specification and preview changes",
        ),
        ("build_release", "Build only the native release profile"),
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
            "find_references" => {
                json!({"type":"object","properties":{"target":{"type":"string","minLength":1}},"required":["target"],"additionalProperties":false})
            }
            "diagnose" => {
                json!({"type":"object","properties":{"spec":{"type":"object"}},"required":["spec"],"additionalProperties":false})
            }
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
fn call(preview: &mut Option<generate::Preview>, name: &str, args: &Value) -> Result<Value> {
    let tool = tools()
        .into_iter()
        .find(|t| t["name"] == name)
        .ok_or("unknown tool")?;
    if !jsonschema::validator_for(&tool["inputSchema"])?.is_valid(args) {
        return Err("invalid arguments".into());
    }
    match name {
        "generate_seed" => generate::seed_summary(),
        "launch_preview" => {
            let (process, url) = generate::launch()?;
            *preview = Some(process);
            Ok(json!({"url":url}))
        }
        "simulate_payment" | "verify_report" | "run_tests" => generate::exercise(name),
        "export_project" => generate::export(),
        "find_references" => {
            let mut paths = vec![];
            references(&read()?, "", args["target"].as_str().unwrap(), &mut paths);
            Ok(json!({"paths":paths}))
        }
        "diagnose" => match validate(&args["spec"]) {
            Ok(()) => Ok(json!({"valid":true})),
            Err(reason) => {
                let path = reason.split(':').next().unwrap_or("");
                let hint = if path.contains("permission") || path.contains("allow") {
                    "核對角色授權、資料綁定與 Runtime 唯讀白名單"
                } else if path.contains("version") {
                    "指定支援版本 0.1"
                } else if path.contains("fields") {
                    "核對欄位型別與引用它的金額或識別碼"
                } else {
                    "依 get_schema 修正欄位，再以 find_references 檢查引用"
                };
                Ok(json!({"valid":false,"path":path,"reason":reason,"hint":hint}))
            }
        },
        "undo" => {
            let _lock = lock_spec()?;
            if !fs::symlink_metadata(".undo.json")?.is_file() {
                return Err("unsafe history".into());
            }
            let record: Value = serde_json::from_slice(&fs::read(".undo.json")?)?;
            if record["after"] != generate::hash(&read()?.to_string()) {
                return Err("project changed".into());
            }
            let before = &record["spec"];
            validate(before)?;
            let diff = generate::preview(before.clone())?;
            save(Path::new("."), before, false)?;
            Ok(diff)
        }
        "build_release" => generate::build(true),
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
            let _lock = if args["dry_run"] == false {
                Some(lock_spec()?)
            } else {
                None
            };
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

fn lock_spec() -> Result<fs::File> {
    let file = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(".spec.lock")?;
    file.try_lock()?;
    Ok(file)
}
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [flag] if flag == "--version" || flag == "-V" => {
            println!(
                "business-engine {} ({})",
                env!("CARGO_PKG_VERSION"),
                env!("ABE_GIT_SHA")
            );
            Ok(())
        }
        [] => platform::serve(),
        [cmd] if cmd == "platform" => platform::serve(),
        [cmd] if cmd == "studio" => generate::studio(),
        [cmd] if cmd == "studio-save" => {
            let body: Value = serde_json::from_reader(std::io::stdin())?;
            let _lock = lock_spec()?;
            let mut s = read()?;
            if body["revision"] != generate::hash(&s.to_string()) {
                return Err("revision conflict".into());
            }
            *s.pointer_mut("/pages/0/blocks").ok_or("missing page")? = body["blocks"].clone();
            validate(&s)?;
            save(Path::new("."), &s, false)?;
            println!("{}", generate::hash(&s.to_string()));
            Ok(())
        }

        [cmd, name] if cmd == "new" && name != "." => {
            init(Path::new(name))?;
            Ok(())
        }
        [cmd, name]
            if cmd == "build"
                && Path::new(name)
                    .file_name()
                    .is_some_and(|n| n == name.as_str())
                && fs::symlink_metadata(name)?.is_dir() =>
        {
            env::set_current_dir(name)?;
            println!("{}", generate::build(false)?);
            Ok(())
        }
        [cmd] if cmd == "mcp" => {
            let mut preview = None;
            stdio::serve("business-engine", tools, |name, args| {
                call(&mut preview, name, args)
            })
        }
        _ => Err("usage: business-engine [platform | studio | new NAME | build NAME | mcp]".into()),
    }
}

fn references(value: &Value, path: &str, target: &str, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if let (Some(entity), Some(field)) =
                (value["entity"].as_str(), value["amount_field"].as_str())
                && target == format!("{entity}.{field}")
            {
                out.push(format!("{path}/amount_field"))
            }
            for (key, item) in map {
                if key != "id" {
                    references(item, &format!("{path}/{key}"), target, out)
                }
            }
        }
        Value::Array(arr) => {
            for (i, item) in arr.iter().enumerate() {
                references(item, &format!("{path}/{i}"), target, out)
            }
        }
        Value::String(s)
            if s == target || s.split_once('.').is_some_and(|(id, _)| id == target) =>
        {
            out.push(path.to_owned())
        }
        _ => {}
    }
}
