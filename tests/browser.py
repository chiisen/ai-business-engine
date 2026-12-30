"""Run after cargo build with Chromium available to Playwright."""
import csv
from datetime import date, timedelta
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile

def unpack(archive, executable, dest):
    from zipfile import ZipFile
    # 直接測試交付的 ZIP，避免建置目錄中的檔案掩蓋漏包。
    with ZipFile(archive) as package:
        assert package.read('THIRD-PARTY.txt').strip()
        assert executable in package.read('LAUNCH.txt').decode()
        binary = Path(package.extract(executable, dest))
        if os.name != 'nt':
            assert package.getinfo(executable).external_attr >> 16 & 0o100
            binary.chmod(0o755)
        return binary

os.environ['DEMO_HEADLESS']='1'
suffix = '.exe' if os.name == 'nt' else ''
engine = Path(('target/release/business-engine' if os.environ.get('PLATFORM_PACKAGE_NAME') else 'target/debug/business-engine')+suffix).resolve()
npm = 'npm.cmd' if os.name == 'nt' else 'npm'
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    data_home = root/'app-home'
    os.environ['BUSINESS_ENGINE_HOME'] = str(data_home)
    os.environ.pop('STUDIO_PREFERENCES',None)
    demo_db = data_home/'apps/payment-demo/demo/demo.sqlite'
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
        spec=tool('init_project')
        tool('apply_changes',dry_run=False,changes=[
            dict(path='/reports',value=[dict(spec['reports'][0],export=['xlsx','csv'])]),
            dict(path='/runtime_mcp',value=dict(spec['runtime_mcp'],tools=['export_report'])),
            dict(path='/roles/manager/allow',value=spec['roles']['manager']['allow']+['revenue.export'])])
        diff = tool('preview_diff')
        tool('generate_code', revision=diff['revision'])
        assert not any(tool('preview_diff')[k] for k in ('added','removed','changed'))
        (root/'secret.log').write_text('excluded')
        tool('export_project')
        assert not (root/'export/secret.log').exists()
        builder.stdin.close()
    out = root / 'export'
    web = out / 'web'
    subprocess.run([npm, 'ci', '--ignore-scripts', '--no-audit'], cwd=web, check=True)
    subprocess.run([npm, 'run', 'build'], cwd=web, check=True)
    assert 'data:font/woff2' in (web / 'dist/app.css').read_text()
    assert not list((web / "dist").glob("*.woff2"))
    package = os.environ.get('PACKAGE_NAME')
    mode='release' if package else 'debug'
    subprocess.run(['cargo','build','--locked','-q']+(['--release'] if package else []),cwd=out,check=True)
    binary=out / ('target/'+mode+'/payment-demo'+suffix)
    if os.environ.get('ABE_TEST_IDENTITY') == '1':
        subprocess.run([sys.executable, 'postgres/identity_ci.py', str(out)], check=True)
    if package:
        from zipfile import ZipFile, ZIP_DEFLATED
        from hashlib import sha256
        archive=Path(package+'.zip')
        with ZipFile(archive,'w',compression=ZIP_DEFLATED) as z:
            z.write(binary,binary.name)
            z.writestr('LAUNCH.txt',
                'Payment demo (simulated orders only). Extract the ZIP first.\n'
                'Windows: run payment-demo.exe from Explorer or PowerShell (.\\payment-demo.exe).\n'
                'macOS and Linux: chmod +x payment-demo && ./payment-demo\n'
                'Data: ~/.ai-business-engine/apps/payment-demo/demo. Use an absolute BUSINESS_ENGINE_HOME to choose the data root.\n'
                'When older data exists in the working directory, choose --portable for that directory or --user-data for the user directory.\n'
                'Keep the data directory when updating the executable. Start standalone with payment-demo standalone.\n'
                'For project creation, download the separate AI Business Engine platform.\n')
            z.write(web/'FONT-LICENSE.txt','FONT-LICENSE.txt')
            z.write(out/'Cargo.lock','Cargo.lock')
            z.write(web/'package-lock.json','package-lock.json')
            meta=json.loads(subprocess.check_output(['cargo','metadata','--format-version','1','--locked'],cwd=out))
            notices=[f"{p['name']} {p['version']} {p['license']}" for p in meta['packages'] if p['source']]
            z.writestr('THIRD-PARTY.txt','Vue 3.5.48 MIT\nNoto Sans TC OFL-1.1\n'+'\n'.join(sorted(notices)))
        Path(package+'.sha256').write_text(sha256(archive.read_bytes()).hexdigest()+'  '+archive.name+'\n')
        binary=unpack(archive,binary.name,root/'demo-package')
    print('Native build passed',flush=True)
    export_start=date(2010,1,1)
    limit_end=str(export_start+timedelta(days=3661))
    over_limit_period=dict(start=str(export_start),end=str(export_start+timedelta(days=3662)))
    export_dates=[str(export_start+timedelta(days=day)) for day in range(3662) if day!=1]
    foreign_tenant='00000000-0000-0000-0000-000000009999'
    with subprocess.Popen([binary],cwd=root,stderr=subprocess.PIPE,text=True) as app:
        try:
            url=app.stderr.readline().strip()
            assert url.startswith('http://127.0.0.1:'),url
            assert demo_db.is_file()
            assert not (root/'.payment-demo').exists()
            with sqlite3.connect(demo_db) as db:
                db.executemany("""INSERT INTO ledger
                    SELECT tenant_id,id,?,?,?,'TWD',? FROM orders ORDER BY id LIMIT 1""",
                    [(key,kind,amount,instant)
                     for key,amount,instant in [('test-safe-limit-a',9007199254740991,'2026-02-03T00:00:00Z'),
                                                ('test-safe-limit-b',2,'2026-02-04T00:00:00Z')]
                     for kind in ('captured','refunded')])
                db.executemany("""INSERT INTO ledger
                    SELECT tenant_id,id,?,'captured',1,'TWD',? FROM orders ORDER BY id LIMIT 1""",
                    [('test-export-day-'+day,day+'T00:00:00Z') for day in export_dates])
                # 另一租戶獨有的日期在成功區間內，可檢出界線計算與匯出內容的越界。
                db.execute('INSERT INTO tenants VALUES(?)',(foreign_tenant,))
                db.execute("INSERT INTO orders(id,tenant_id,owner_id,amount,status,created_at) VALUES(?1,?1,?1,99,'paid','2010-01-02T00:00:00Z')",(foreign_tenant,))
                db.execute("INSERT INTO ledger VALUES(?1,?1,'test-export-day-foreign','captured',99,'TWD','2010-01-02T00:00:00Z')",(foreign_tenant,))
            db.close()
            subprocess.run(['node','browser.mjs',url,over_limit_period['start'],limit_end,over_limit_period['end']],cwd=web,check=True)
            import xml.etree.ElementTree as ET
            from zipfile import ZipFile
            with ZipFile(web/'test.xlsx') as workbook:
                sheet=ET.fromstring(workbook.read('xl/worksheets/sheet1.xml'))
                assert [int(sheet.find(f'.//{{*}}c[@r="D{i}"]/{{*}}v').text) for i in (2,3)]==[1200,-300]
            with (web/'export-limit.csv').open(encoding='utf-8-sig',newline='') as csv_file:
                rows=list(csv.reader(csv_file))
                assert [row[0] for row in rows[1:]]==export_dates[:3660]
                assert all(row[1:4]==['1','0','1'] for row in rows[1:])
            with ZipFile(web/'export-limit.xlsx') as workbook:
                sheet=ET.fromstring(workbook.read('xl/worksheets/sheet1.xml'))
                rows=sheet.findall('.//{*}row')
                assert len(rows)==3661
                assert all(row.find(f'{{*}}c[@r="D{i}"]/{{*}}v').text=='1' for i,row in enumerate(rows[1:],2))
            for role in ['sales','manager']:
                with subprocess.Popen([binary,'mcp'],cwd=root,
                                      env=dict(os.environ,DEMO_ROLE=role),stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE,text=True) as builder:
                    rpc('initialize', dict(protocolVersion='2025-11-25'))
                    rpc('notifications/initialized', {}, True)
                    names=[tool['name'] for tool in rpc('tools/list',{})['tools']]
                    assert names==(['list_orders'] if role=='sales' else ['list_orders','get_revenue_report','export_report'])
                    for kind in ('csv','xlsx'):
                        rejected=rpc('tools/call',dict(name='export_report',arguments=dict(format=kind,period=over_limit_period)))
                        assert rejected['isError']
                        text=rejected['content'][0]['text']
                        assert text==('forbidden' if role=='sales' else 'The report exceeds the export limit. Select a shorter date range.')
                    assert tool('list_orders')['total']==(500 if role=='sales' else 1000)
                    for name in ['generate_code','sql','refund']:
                        assert rpc('tools/call',dict(name=name,arguments={}))['isError']
                    if role=='sales':
                        assert rpc('tools/call',dict(name='get_revenue_report',arguments={}))['isError']
                    else:
                        assert tool('get_revenue_report',start='2026-01-31',end='2026-02-02')['net']==900
                        result=rpc('tools/call',dict(name='get_revenue_report',
                            arguments=dict(start='2026-02-03',end='2026-02-05')))
                        assert result['isError']
                        assert 'safe integer limit' in result['content'][0]['text']
                    builder.stdin.close()
        finally:
            app.terminate()
    with subprocess.Popen([binary],cwd=root,
                          env=dict(os.environ,DEMO_ROLE='sales'),
                          stderr=subprocess.PIPE,text=True) as sales_app:
        try:
            sales_url=sales_app.stderr.readline().strip()
            assert sales_url.startswith('http://127.0.0.1:'),sales_url
            import http.cookiejar, urllib.request, urllib.error
            jar=http.cookiejar.CookieJar()
            opener=urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))
            opener.open(sales_url+'/').read()
            for kind in ('csv','xlsx'):
                ep=f"/revenue/{kind}?start={over_limit_period['start']}&end={over_limit_period['end']}"
                try:
                    opener.open(sales_url+ep)
                    raise AssertionError('expected 403 for '+ep)
                except urllib.error.HTTPError as err:
                    assert err.code==403,(ep,err.code)
                    assert json.load(err)=={'error':403}
        finally:
            sales_app.terminate()
    with sqlite3.connect(demo_db) as db:
        db.execute("DELETE FROM ledger WHERE transaction_id IN (?,?) OR transaction_id LIKE 'test-export-day-%'",
                   ('test-safe-limit-a','test-safe-limit-b'))
        db.execute('DELETE FROM orders WHERE id=?',(foreign_tenant,))
        db.execute('DELETE FROM tenants WHERE id=?',(foreign_tenant,))
    db.close()
    alternate=root/'another-working-directory'
    alternate.mkdir()
    replacement=alternate/binary.name
    shutil.copy2(binary,replacement)
    with subprocess.Popen([replacement],cwd=alternate,stderr=subprocess.PIPE,text=True) as restarted:
        try:
            restarted_url=restarted.stderr.readline().strip()
            assert restarted_url.startswith('http://127.0.0.1:'),restarted_url
            subprocess.run(['node','browser.mjs',restarted_url,'restart'],cwd=web,check=True)
        finally:
            restarted.terminate()
    def maintenance(op, confirm='YES'):
        return subprocess.run([replacement,'demo',op],cwd=alternate,
                              input=confirm+'\n',text=True,capture_output=True,timeout=15).returncode
    def totals(database=demo_db):
        with sqlite3.connect(database) as db:
            result=db.execute('SELECT (SELECT count(*) FROM orders),count(*),sum(amount) FROM ledger').fetchone()
        db.close()
        return result
    assert totals()==(1000,2,1500)
    assert not (alternate/'.payment-demo').exists()
    assert maintenance('--backup')==0
    backup=demo_db.with_name('backup.sqlite')
    assert totals(backup)==totals()
    assert maintenance('--backup')!=0
    assert maintenance('--reset','NO')!=0
    assert totals()==(1000,2,1500)
    valid_backup=backup.read_bytes()
    with sqlite3.connect(backup) as db:
        db.execute('PRAGMA application_id=12345')
    db.close()
    assert maintenance('--restore')!=0
    assert totals()==(1000,2,1500)
    backup.write_bytes(valid_backup)
    assert maintenance('--reset')==0
    assert totals()==(1000,0,None)
    assert maintenance('--restore')==0
    assert totals()==(1000,2,1500)
    legacy_db=root/'.payment-demo/demo.sqlite'
    legacy_db.parent.mkdir()
    shutil.copyfile(demo_db,legacy_db)
    with sqlite3.connect(legacy_db) as db:
        db.execute("UPDATE ledger SET amount=301 WHERE kind='refunded'")
    db.close()
    rpc_requests=[
        dict(jsonrpc='2.0',id=1,method='initialize',params={'protocolVersion':'2025-11-25'}),
        dict(jsonrpc='2.0',method='notifications/initialized',params={}),
        dict(jsonrpc='2.0',id=2,method='tools/call',params={'name':'get_revenue_report','arguments':{
            'start':'2026-01-31','end':'2026-02-02'}}),
    ]
    mcp_input=''.join(json.dumps(message)+'\n' for message in rpc_requests)
    def demo_mcp(*flags, home=data_home, cwd=root):
        return subprocess.run([replacement,*flags,'mcp'],cwd=cwd,
                              env=dict(os.environ,BUSINESS_ENGINE_HOME=str(home),DEMO_ROLE='manager'),
                              input=mcp_input,text=True,capture_output=True,timeout=15)
    def mcp_net(result):
        assert result.returncode==0,result.stderr
        messages=[json.loads(line) for line in result.stdout.splitlines()]
        assert len(messages)==2
        return json.loads(messages[1]['result']['content'][0]['text'])['net']
    for home in (root/'empty-user-home',data_home):
        rejected=demo_mcp(home=home)
        assert rejected.returncode!=0 and rejected.stdout==''
        assert '--portable' in rejected.stderr and '--user-data' in rejected.stderr
    assert not (root/'empty-user-home').exists()
    assert totals(legacy_db)==(1000,2,1501) and totals()==(1000,2,1500)
    assert mcp_net(demo_mcp('--portable'))==899
    assert mcp_net(demo_mcp('--user-data'))==900
    assert mcp_net(demo_mcp(cwd=alternate))==900
    print('Native execution passed',flush=True)
    assert subprocess.run([binary,'server'],cwd=root,capture_output=True).returncode!=0
    with subprocess.Popen([replacement,'standalone'],cwd=alternate,stderr=subprocess.PIPE,text=True) as single:
        try:
            assert single.stderr.readline().startswith('http://127.0.0.1:')
        finally:
            single.terminate()
    standalone=data_home/'apps/payment-demo/standalone/business.sqlite'
    db=sqlite3.connect(standalone)
    assert db.execute('SELECT count(*) FROM orders').fetchone()==(0,)
    db.close()
    assert not (alternate/'.payment-standalone').exists()
    legacy_standalone=root/'.payment-standalone/business.sqlite'
    legacy_standalone.parent.mkdir()
    shutil.copyfile(standalone,legacy_standalone)
    rejected=subprocess.run([replacement,'standalone'],cwd=root,capture_output=True,text=True,timeout=10)
    assert rejected.returncode!=0 and '--portable' in rejected.stderr and '--user-data' in rejected.stderr
    with subprocess.Popen([replacement,'--portable','standalone'],cwd=root,stderr=subprocess.PIPE,text=True) as single:
        try:
            assert single.stderr.readline().startswith('http://127.0.0.1:')
        finally:
            single.terminate()
    shutil.copyfile(demo_db,standalone)
    assert subprocess.run([replacement,'--user-data','standalone'],cwd=root,capture_output=True,timeout=10).returncode!=0
    assert totals()==(1000,2,1500)
    platform_package=os.environ.get('PLATFORM_PACKAGE_NAME')
    if platform_package:
        from zipfile import ZipFile, ZIP_DEFLATED
        from hashlib import sha256
        plat_bin=Path('target/release/business-engine'+suffix)
        archive=Path(platform_package+'.zip')
        with ZipFile(archive,'w',compression=ZIP_DEFLATED) as z:
            z.write(plat_bin,plat_bin.name)
            z.write('README.md','README.md')
            z.write('Cargo.lock','Cargo.lock')
            meta=json.loads(subprocess.check_output(['cargo','metadata','--format-version','1','--locked']))
            notices=[f"{p['name']} {p['version']} {p['license']}" for p in meta['packages'] if p['source']]
            z.writestr('THIRD-PARTY.txt','\n'.join(sorted(notices)))
            z.writestr('LAUNCH.txt',
                'AI Business Engine Platform\n'
                '===========================\n'
                'Start without AI API keys: run business-engine (or business-engine.exe on Windows).\n'
                'Standalone demo (payment-demo) is packaged separately.\n'
                'Exporting/building generated apps requires Rust (cargo) and Node.js (npm).\n'
                'macOS: run ./business-engine after verifying the ZIP checksum.\n'
                'Linux: chmod +x business-engine && ./business-engine\n'
                'Windows: run business-engine.exe from terminal or Explorer.\n')
        Path(platform_package+'.sha256').write_text(sha256(archive.read_bytes()).hexdigest()+'  '+archive.name+'\n')
        engine=unpack(archive,plat_bin.name,root/'platform-package')
    platform_home=root/'platform-home'
    unlinked_app=platform_home/'apps/payment-demo/demo/demo.sqlite'
    unlinked_app.parent.mkdir(parents=True)
    shutil.copyfile(demo_db,unlinked_app)
    same_name=root/'same-name-external-project'
    same_name.mkdir()
    shutil.copyfile(root/'project.json',same_name/'project.json')
    platform_env=dict(os.environ,BUSINESS_ENGINE_HOME=str(platform_home))
    platform_env.pop('OPENAI_API_KEY',None)
    platform_env.pop('BUSINESS_ENGINE_STUDIO_PREFERENCES',None)
    # 模擬下載者尚未安裝建置工具的環境，確認仍能開啟原專案。
    platform_env['PATH']=str(root/'empty-path')
    with subprocess.Popen([engine,'platform'],cwd=root,
                          env=platform_env,
                          stderr=subprocess.PIPE,text=True) as plat:
        try:
            plat_url=plat.stderr.readline().strip()
            assert plat_url.startswith('http://127.0.0.1:'),plat_url
            subprocess.run(['node',str(Path('templates/web/platform-check.mjs').resolve()),plat_url,str(root)],
                           cwd=Path('templates/web'),check=True)
            assert json.loads((root/'project.json').read_text())['pages'][0]['title']=='金流管理'
            assert json.loads((platform_home/'projects/shop-app/project.json').read_text())['pages'][0]['title']=='商店後台'
            assert not (platform_home/'projects/cancelled-app').exists()
            assert json.loads((platform_home/'projects/tpl-one/project.json').read_text())['pages'][0]['title']=='副本一'
            tpl_two=json.loads((platform_home/'projects/tpl-two/project.json').read_text())
            assert tpl_two['pages'][0]['title']=='金流管理'
            assert tpl_two['pages'][0]['blocks'][1]['type']=='line_chart'
            assert tpl_two['pages'][0]['blocks'][1]['bind']=='revenue.captured'
            import urllib.request, urllib.error
            def plat_post(ep, data):
                req=urllib.request.Request(plat_url+ep,data=json.dumps(data).encode(),
                    headers={'Content-Type':'application/json','Origin':plat_url,'X-Platform-Request':'1'})
                return urllib.request.urlopen(req)
            plat_post('/api/projects/open',{'path':str(same_name)})
            external_db=json.load(urllib.request.urlopen(plat_url+'/api/projects/database'))
            assert not external_db['db_exists']
            try:
                plat_post('/api/projects/database/backup',{})
                raise AssertionError('expected rejection for an unrelated fixed database')
            except urllib.error.HTTPError as err:
                assert err.code==400
            assert not unlinked_app.with_name('backup.sqlite').exists()
            plat_post('/api/projects/open',{'path':str(root)})
            (root/'.payment-demo/backup.sqlite').unlink(missing_ok=True)
            assert plat_post('/api/projects/database/backup',{}).status==201
            assert (root/'.payment-demo/backup.sqlite').exists()
            assert plat_post('/api/projects/database/restore',{'confirm':True}).status==200
            # Cross-project / wrong marker backup must be rejected
            wrong=sqlite3.connect(root/'.payment-demo/backup.sqlite')
            wrong.execute('PRAGMA application_id = 12345')
            wrong.commit()
            wrong.close()
            try:
                plat_post('/api/projects/database/restore',{'confirm':True})
                raise AssertionError('expected cross-project rejection')
            except urllib.error.HTTPError as err:
                assert err.code==400
            assert totals(legacy_db)==(1000,2,1501)
            assert totals(unlinked_app)==totals()==(1000,2,1500)
        finally:
            plat.terminate()
    with subprocess.Popen([engine,'platform'],cwd=root,
                          env=platform_env,
                          stderr=subprocess.PIPE,text=True) as plat2:
        try:
            plat2_url=plat2.stderr.readline().strip()
            assert plat2_url.startswith('http://127.0.0.1:'),plat2_url
            import urllib.request
            state=json.loads(urllib.request.urlopen(plat2_url+'/api/state').read())
            assert state['current_project']['name']=='payment-demo'
            assert len(state['recent_projects'])>=4
            tpls=json.loads(urllib.request.urlopen(plat2_url+'/api/templates').read())['templates']
            assert len(tpls)>=6
            release=json.loads(urllib.request.urlopen(plat2_url+'/api/projects/release-status').read())
            assert release['toolchains']=={'cargo':False,'npm':False},release['toolchains']
        finally:
            plat2.terminate()
    print('Platform dashboard passed',flush=True)
