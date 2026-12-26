mod generate;
mod stdio;
use business_engine::{SCHEMA, parse, validate};
use serde_json::{Value, json};
use std::{env, fs, io::Write, path::Path};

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
        _ => Err("usage: business-engine new NAME | build NAME | mcp".into()),
    }
}
