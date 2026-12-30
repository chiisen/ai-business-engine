"""Run after cargo build --locked with Chromium available to Playwright."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

engine = Path("target/debug/business-engine" + (".exe" if os.name == "nt" else "")).resolve()
npm = "npm.cmd" if os.name == "nt" else "npm"
spec = json.loads(Path("examples/crm.json").read_text(encoding="utf8"))
spec["entities"].append(dict(spec["entities"][0], id="private_contacts"))
spec["roles"]["manager"]["allow"].append("private_contacts.list")
spec["roles"]["auditor"] = dict(scope="tenant", allow=[
    "customers.list", "customers.create", "follow_ups.list"])
customers, follow = spec["pages"][0]["blocks"]
private = dict(customers, source="private_contacts.list", permission="private_contacts.list")
spec["pages"] = [
    dict(id="overview", title="Overview", blocks=[follow, customers]),
    dict(id="directory", title="Directory", blocks=[customers]),
    dict(id="restricted", title="Restricted", blocks=[private]),
]

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    (root / "project.json").write_text(json.dumps(spec), encoding="utf8")
    env = dict(os.environ, BUSINESS_ENGINE_HOME=str(root / "home"), APP_ROLE="auditor")
    env.pop("STUDIO_PREFERENCES", None)
    with subprocess.Popen([engine, "mcp"], cwd=root, env=env, text=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as builder:
        def rpc(method, params, notify=False):
            request = dict(jsonrpc="2.0", method=method, params=params)
            if not notify:
                request["id"] = 1
            print(json.dumps(request), file=builder.stdin, flush=True)
            if not notify:
                return json.loads(builder.stdout.readline())["result"]

        def tool(name, **args):
            result = rpc("tools/call", dict(name=name, arguments=args))
            assert not result["isError"], result
            return json.loads(result["content"][0]["text"])

        rpc("initialize", dict(protocolVersion="2025-11-25"))
        rpc("notifications/initialized", {}, True)
        preview = tool("launch_preview")["url"]
        tool("generate_code", revision=tool("preview_diff")["revision"])
        out = root / "generated"
        for args in (["ci", "--ignore-scripts", "--no-audit"], ["run", "build"]):
            subprocess.run([npm, *args], cwd=out / "web", check=True)
        subprocess.run(["cargo", "build", "--locked", "-q", "--target-dir", "target"], cwd=out, check=True)
        binary = out / "target/debug" / (spec["project"] + engine.suffix)
        with subprocess.Popen([binary], cwd=out, env=env, stderr=subprocess.PIPE, text=True) as app:
            try:
                url = app.stderr.readline().strip()
                assert url.startswith("http://127.0.0.1:"), url
                subprocess.run(["node", "templates/web/pages.mjs", preview, url], check=True)
            finally:
                app.terminate()
