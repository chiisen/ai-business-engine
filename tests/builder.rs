use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
const BIN: &str = env!("CARGO_BIN_EXE_business-engine");
fn session(root: &Path, calls: Vec<(&str, Value)>) -> Vec<Value> {
    let mut child = Command::new(BIN)
        .current_dir(root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(move||{
 for msg in [json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),json!({"method":"notifications/initialized"}),json!({"id":2,"method":"tools/list"})].into_iter().chain(calls.into_iter().enumerate().map(|(i,(name,args))|json!({"id":3+i,"method":"tools/call","params":{"name":name,"arguments":args}}))){
 let mut msg=msg;msg["jsonrpc"]=json!("2.0");writeln!(stdin,"{msg}").unwrap();
 }
 });
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let replies: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
        assert!(replies[1]["result"]["tools"].as_array().unwrap().len() >= 6);
        replies[2..].iter().map(|r| r["result"].clone()).collect()
    })
}
#[test]
fn editing() {
    let d = tempfile::tempdir().unwrap();
    let run = |name: &str| {
        Command::new(BIN)
            .current_dir(d.path())
            .args(["new", name])
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(!run("../escape"));
    assert!(run("test"));
    assert!(!run("test"));
    let root = d.path().join("test");
    let file = root.join("project.json");
    let before = fs::read(&file).unwrap();
    let change = json!({"path":"/seed/orders","value":5});
    let results = session(
        &root,
        vec![
            ("init_project", json!({})),
            ("get_summary", json!({"path":"../"})),
            ("get_schema", json!({})),
            ("list_blocks", json!({})),
            ("validate", json!({})),
            ("apply_changes", json!({"changes":[change]})),
            (
                "apply_changes",
                json!({"dry_run":false,"changes":[change,{"path":"/payments/0/entity","value":"unknown"}]}),
            ),
        ],
    );
    assert_eq!(
        results
            .iter()
            .map(|r| r["isError"].as_bool().unwrap())
            .collect::<Vec<_>>(),
        [true, true, false, false, false, false, true]
    );
    assert_eq!(fs::read(&file).unwrap(), before);
    let saved = session(
        &root,
        vec![("apply_changes", json!({"dry_run":false,"changes":[change]}))],
    );
    assert_eq!(saved[0]["isError"], false);
    assert_eq!(
        business_engine::parse(&fs::read_to_string(file).unwrap()).unwrap()["seed"]["orders"],
        5
    );
}
#[test]
fn init_once() {
    let d = tempfile::tempdir().unwrap();
    let result = session(
        d.path(),
        vec![("init_project", json!({})), ("init_project", json!({}))],
    );
    assert_eq!(result[0]["isError"], false);
    assert_eq!(result[1]["isError"], true);
}
#[cfg(unix)]
#[test]
fn no_symlink() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("project");
    fs::create_dir(&root).unwrap();
    fs::write(
        d.path().join("outside"),
        include_str!("../examples/payment-demo.json"),
    )
    .unwrap();
    std::os::unix::fs::symlink("../outside", root.join("project.json")).unwrap();
    assert_eq!(
        session(&root, vec![("get_summary", json!({}))])[0]["isError"],
        true
    );
}

fn tool(root: &Path, name: &str, args: Value) -> Value {
    let reply = &session(root, vec![(name, args)])[0];
    assert_eq!(reply["isError"], false, "{reply}");
    serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap()
}
#[test]
fn generate() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    tool(root, "init_project", json!({}));
    fs::write(root.join("custom.rs"), "manual").unwrap();
    let diff = tool(root, "preview_diff", json!({}));
    assert!(!root.join("generated").exists());
    let args = json!({"revision":diff["revision"]});
    assert_eq!(tool(root, "generate_code", args.clone()), diff);
    for key in ["added", "removed", "changed"] {
        assert_eq!(tool(root, "generate_code", args.clone())[key], json!([]));
    }
    for bad in [
        json!({"revision":"old"}),
        json!({"revision":diff["revision"],"template":"other"}),
        json!({"revision":diff["revision"],"path":"../"}),
    ] {
        assert_eq!(
            session(root, vec![("generate_code", bad)])[0]["isError"],
            true
        );
    }
    let file = root.join("generated/src/lib.rs");
    fs::write(&file, "manual edit").unwrap();
    assert_eq!(
        session(root, vec![("generate_code", args)])[0]["isError"],
        true
    );
    assert_eq!(fs::read_to_string(file).unwrap(), "manual edit");
    assert_eq!(
        fs::read_to_string(root.join("custom.rs")).unwrap(),
        "manual"
    );
}
#[test]
fn crud_spec() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let mut spec = tool(root, "init_project", json!({}));
    spec["roles"]["exporter"] = json!({"scope":"tenant","allow":["revenue.read","revenue.export"]});
    spec["reports"][0]["export"] = json!(["csv", "xlsx"]);
    spec["roles"]["reviewer"] = json!({"scope":"tenant","allow":["checkout.review"]});
    spec["roles"]["manager"]["allow"]
        .as_array_mut()
        .unwrap()
        .push(json!("checkout.request_refund"));
    spec["runtime_mcp"]["tools"] = json!([
        "get_order",
        "get_dashboard",
        "compare_periods",
        "get_payment_statistics",
        "list_failed_payments",
        "get_reconciliation_report",
        "request_refund",
        "export_report"
    ]);
    spec["roles"]["manager"]["allow"]
        .as_array_mut()
        .unwrap()
        .extend(["create", "update", "delete"].map(|op| json!(format!("orders.{op}"))));
    fs::write(root.join("project.json"), spec.to_string()).unwrap();
    let diff = tool(root, "preview_diff", json!({}));
    tool(root, "generate_code", json!({"revision":diff["revision"]}));
    assert!(
        fs::read_to_string(root.join("generated/web/client.ts"))
            .unwrap()
            .contains("deleteOrder")
    );
}

#[test]
fn isolated_demo() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    tool(root, "init_project", json!({}));
    let first = tool(root, "generate_seed", json!({}));
    assert_eq!(first["orders"], 1000);
    assert_eq!(first["days"], 90);
    assert_eq!(first, tool(root, "generate_seed", json!({})));
    assert_eq!(
        session(
            root,
            vec![("launch_preview", json!({"database":"production"}))]
        )[0]["isError"],
        true
    );
    assert!(
        tool(root, "launch_preview", json!({}))["url"]
            .as_str()
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    assert!(!root.join(".payment-demo").exists());
}

#[test]
fn isolated_month_boundary() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    tool(root, "init_project", json!({}));
    assert_eq!(tool(root, "verify_report", json!({}))["net"], 900);
    assert_eq!(
        session(root, vec![("run_tests", json!({"command":"other"}))])[0]["isError"],
        true
    );
}
#[test]
fn maintenance() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let mut spec = tool(root, "init_project", json!({}));
    assert_eq!(
        tool(root, "find_references", json!({"target":"orders.amount"}))["paths"],
        json!(["/payments/0/amount_field"])
    );
    spec["spec_version"] = json!("unknown");
    assert_eq!(
        tool(root, "diagnose", json!({"spec":spec}))["path"],
        "/spec_version"
    );
    fs::write(root.join("data.sqlite"), "untouched").unwrap();
    tool(
        root,
        "apply_changes",
        json!({"dry_run":false,"changes":[{"path":"/seed/orders","value":7}]}),
    );
    assert!(
        tool(root, "undo", json!({}))["added"]
            .as_array()
            .unwrap()
            .len()
            > 1
    );
    assert_eq!(tool(root, "get_summary", json!({}))["seed"]["orders"], 1000);
    assert_eq!(
        fs::read_to_string(root.join("data.sqlite")).unwrap(),
        "untouched"
    );
    assert_eq!(
        session(root, vec![("build_release", json!({"command":"publish"}))])[0]["isError"],
        true
    );
}
