"""Run after cargo build with Chromium available to Playwright."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

engine = Path('target/debug/business-engine').resolve()
npm = 'npm.cmd' if os.name == 'nt' else 'npm'
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    with subprocess.Popen([engine, 'mcp'], cwd=root, text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as builder:
        def rpc(method, params, notify=False):
            req = dict(jsonrpc='2.0', method=method, params=params)
            if not notify:
                req['id'] = 1
            print(json.dumps(req), file=builder.stdin, flush=True)
            if not notify:
                return json.loads(builder.stdout.readline())['result']

        def tool(name, **args):
            result = rpc('tools/call', dict(name=name, arguments=args))
            assert not result['isError'], result
            return json.loads(result['content'][0]['text'])

        rpc('initialize', dict(protocolVersion='2025-11-25'))
        rpc('notifications/initialized', {}, True)
        tool('init_project')
        diff = tool('preview_diff')
        tool('generate_code', revision=diff['revision'])
        assert not any(tool('preview_diff')[k] for k in ('added','removed','changed'))
        builder.stdin.close()
    out = root / 'generated'
    web = out / 'web'
    subprocess.run([npm, 'ci', '--ignore-scripts', '--no-audit'], cwd=web, check=True)
    subprocess.run([npm, 'run', 'build'], cwd=web, check=True)
    subprocess.run(['cargo','build','--locked','-q'],cwd=out,check=True)
    with subprocess.Popen([out / 'target/debug/payment-demo'],cwd=root,stderr=subprocess.PIPE,text=True) as app:
        try:
            url=app.stderr.readline().strip()
            assert url.startswith('http://127.0.0.1:'),url
            subprocess.run(['node','browser.mjs',url],cwd=web,check=True)
        finally:
            app.terminate()
