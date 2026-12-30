"""Integration check for an isolated Unix-socket PostgreSQL test cluster only."""
from pathlib import Path
from http.client import HTTPSConnection
import json
import os
import socket
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import uuid

import jwt
import psycopg
from transfer import migrate

if not Path(os.environ.get('PGHOST', '')).is_absolute() or os.name != 'posix':
    sys.exit('an isolated PostgreSQL Unix socket directory is required')
name='abe_'+uuid.uuid4().hex
binary=Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as tmp, psycopg.connect(autocommit=True) as admin:
    def openssl(*args):
        subprocess.run(['openssl',*args],cwd=tmp,check=True,capture_output=True)
    openssl('req','-x509','-newkey','rsa:2048','-nodes','-keyout','tls.key','-out','tls.crt',
            '-days','1','-subj','/CN=localhost','-addext','subjectAltName=IP:127.0.0.1')
    openssl('genpkey','-algorithm','RSA','-out','sign.key')
    openssl('genpkey','-algorithm','RSA','-out','other.key')
    openssl('pkey','-in','sign.key','-pubout','-out','public.pem')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0))
        addr=f'127.0.0.1:{sock.getsockname()[1]}'
    admin.execute(f'CREATE DATABASE {name}')
    try:
        admin.execute(f'CREATE ROLE {name} LOGIN NOSUPERUSER NOBYPASSRLS')
        with psycopg.connect(dbname=name,autocommit=True) as db:
            migrate(db)
            # 讓受信任測試身分和本機展示的 manager 使用相同主體與租戶。
            tenant=uuid.UUID(int=1)
            db.execute('INSERT INTO tenants VALUES(%s)',(tenant,))
            db.execute('INSERT INTO principals VALUES(%s,%s)',(name,tenant))
            other=uuid.uuid4()
            db.execute('INSERT INTO tenants VALUES(%s)',(other,))
            for key in (tenant,other):
                db.execute("INSERT INTO orders VALUES(%s,%s,%s,1200,'TWD','partially_refunded','2026-01-31T15:59:00Z')",(key,key,key))
                for kind,amount,instant in [('captured',1200,'2026-01-31T15:59:00Z'),('refunded',300,'2026-01-31T16:01:00Z')]:
                    db.execute("INSERT INTO ledger VALUES(%s,%s,%s,%s,%s,'TWD',%s)",(key,key,kind,kind,amount,instant))
            for key,amount,instant in [('safe-limit-a',9007199254740991,'2026-02-03T00:00:00Z'),
                                       ('safe-limit-b',2,'2026-02-04T00:00:00Z')]:
                for kind in ('captured','refunded'):
                    db.execute("INSERT INTO ledger VALUES(%s,%s,%s,%s,%s,'TWD',%s)",(tenant,tenant,key,kind,amount,instant))
            db.execute(f'GRANT SELECT ON principals,ledger TO {name}')
        env=dict(os.environ,ABE_LISTEN=addr,ABE_TLS_CERT='tls.crt',ABE_TLS_KEY='tls.key',
                 ABE_ISSUER='https://issuer.invalid',ABE_AUDIENCE='business',ABE_SUBJECT=str(tenant),
                 ABE_OIDC_PUBLIC_KEY='public.pem',ABE_PG_SOCKET=os.environ['PGHOST'],
                 ABE_DATABASE=name,ABE_DB_USER=name,ABE_MCP_ORIGIN='https://test.invalid',ABE_MCP_ROLE='manager')
        context=ssl.create_default_context(cafile=str(Path(tmp)/'tls.crt'))
        def token_for(age=0,aud='business',key='sign.key',**overrides):
            now=int(time.time())
            claims=dict(iss=env['ABE_ISSUER'],aud=aud,sub=env['ABE_SUBJECT'],auth_time=now-age,
                        exp=now+120,scope='revenue.read')
            claims.update(overrides)
            return jwt.encode(claims,(Path(tmp)/key).read_bytes(),algorithm='RS256')
        def status(age=0,aud='business',message=None,origin='https://test.invalid',**options):
            token=token_for(age,aud,**options)
            req=urllib.request.Request('https://'+addr+'/revenue',headers={'Authorization':'Bearer '+token})
            if message is not None:
                req=urllib.request.Request('https://'+addr+'/mcp',data=json.dumps(message).encode(),headers={
                    'Authorization':'Bearer '+token,'Origin':origin,'Content-Type':'application/json',
                    'MCP-Protocol-Version':'2025-11-25','Accept':'application/json, text/event-stream'})
            try:
                with urllib.request.urlopen(req,context=context,timeout=3) as response:
                    if message and response.status==200:
                        return json.load(response)['result']
                    return response.status
            except urllib.error.HTTPError as e:
                return e.code
        disabled=env.copy()
        del disabled['ABE_MCP_ORIGIN']
        with subprocess.Popen([binary,'server'],env=disabled,cwd=tmp,stderr=subprocess.PIPE) as app:
            try:
                for _ in range(60):
                    try:
                        assert status(message=dict(jsonrpc='2.0',method='initialize',id=1))==404
                        break
                    except urllib.error.URLError:
                        time.sleep(.1)
                else:
                    raise AssertionError('default server unavailable')
            finally:
                app.terminate()
                app.wait()
        with subprocess.Popen([binary,'server'],env=env,cwd=tmp,stderr=subprocess.PIPE) as app:
            try:
                for _ in range(60):
                    try:
                        if status()==200:
                            break
                    except urllib.error.URLError:
                        time.sleep(.1)
                else:
                    raise AssertionError('server did not authorize expected identity')
                # 未信任這次測試產生的憑證時，必須在送出權杖前拒絕連線。
                untrusted=HTTPSConnection(addr,context=ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT),timeout=3)
                try:
                    untrusted.connect()
                except ssl.SSLCertVerificationError:
                    pass
                else:
                    raise AssertionError('unexpected trust in the temporary certificate')
                finally:
                    untrusted.close()
                assert status(301)==403
                assert status(aud='other')==401
                def rpc(method,params=None,**opts):
                    message=dict(jsonrpc='2.0',method=method,params=params or {})
                    if method!='notifications/initialized':
                        message['id']=1
                    return status(message=message,**opts)
                assert rpc('initialize')['protocolVersion']=='2025-11-25'
                assert rpc('notifications/initialized')==202
                assert rpc('tools/list',origin='https://denied.invalid')==403
                assert rpc('tools/list',aud='other')==401
                assert rpc('tools/list',key='other.key')==401
                assert rpc('tools/list',exp=int(time.time())-10)==401
                assert rpc('tools/list',iss='https://wrong.invalid')==401
                assert rpc('tools/list',sub=str(other))==403
                assert rpc('tools/list',sub=str(other),role='manager',tenant=str(tenant))==403
                assert rpc('tools/list',scope='builder')==403
                assert rpc('tools/list',age=301)==403
                assert rpc('tools/list',age=0)['tools']
                assert [t['name'] for t in rpc('tools/list')['tools']]==['get_revenue_report']
                assert rpc('tools/call',dict(name='generate_code'))==403
                args=dict(start='2026-01-31',end='2026-02-02')
                def report(**kwargs):
                    return rpc('tools/call',dict(name='get_revenue_report',arguments=dict(args,**kwargs)))
                assert report(tenant=str(other))==403
                assert report(role='manager')==403
                actual=json.loads(report()['content'][0]['text'])
                assert actual['net']==900 and [r['net'] for r in actual['days']]==[1200,-300]
                assert set(actual)=={'net','currency','days'}
                assert all(set(day)=={'day','captured','refunded','net'} for day in actual['days'])
                local_env=dict(os.environ,BUSINESS_ENGINE_HOME=tmp,DEMO_ROLE='manager')
                messages=[dict(jsonrpc='2.0',id=1,method='initialize',params={'protocolVersion':'2025-11-25'}),
                          dict(jsonrpc='2.0',method='notifications/initialized',params={}),
                          dict(jsonrpc='2.0',id=2,method='tools/call',
                               params=dict(name='get_revenue_report',arguments=args))]
                def local_report():
                    result=subprocess.run([binary,'--user-data','mcp'],cwd=tmp,env=local_env,
                                          input=''.join(json.dumps(m)+'\n' for m in messages),
                                          text=True,capture_output=True,check=True,timeout=15)
                    return json.loads(json.loads(result.stdout.splitlines()[-1])['result']['content'][0]['text'])
                local_report()
                path=Path(tmp)/'apps/payment-demo/demo/demo.sqlite'
                assert path.is_file()
                with sqlite3.connect(path) as local:
                    local.execute('PRAGMA foreign_keys=ON')
                    local.execute('INSERT INTO tenants VALUES(?)',(str(other),))
                    for key in (str(tenant),str(other)):
                        order=str(uuid.uuid4())
                        local.execute("""INSERT INTO orders(id,tenant_id,owner_id,amount,currency,status,created_at)
                            VALUES(?,?,?,1200,'TWD','partially_refunded','2026-01-31T15:59:00Z')""",(order,key,key))
                        for kind,amount,instant in [('captured',1200,'2026-01-31T15:59:00Z'),('refunded',300,'2026-01-31T16:01:00Z')]:
                            local.execute("INSERT INTO ledger VALUES(?,?,?,?,?,'TWD',?)",(key,order,kind,kind,amount,instant))
                local.close()
                assert local_report()==actual
                assert report(start='2026-02-03',end='2026-02-05')==400
                # 重用相同權杖和兩條既有 TLS 連線。禁止客戶端自動重連掩蓋未撤權的長連線。
                token=token_for()
                def persistent(conn):
                    conn.request('POST','/mcp',json.dumps(messages[-1]),{
                        'Authorization':'Bearer '+token,'Origin':env['ABE_MCP_ORIGIN'],
                        'Content-Type':'application/json','MCP-Protocol-Version':'2025-11-25',
                        'Accept':'application/json, text/event-stream'})
                    response=conn.getresponse()
                    payload=response.read()
                    if response.status==200:
                        assert json.loads(json.loads(payload)['result']['content'][0]['text'])==actual
                    else:
                        assert not payload
                    return response.status
                connections=[HTTPSConnection(addr,context=context,timeout=2) for _ in range(3)]
                for conn in connections[:2]:
                    assert persistent(conn)==200
                sockets=[conn.sock for conn in connections[:2]]
                assert all(sockets) and sockets[0] is not sockets[1]
                with psycopg.connect(dbname=name,autocommit=True) as db:
                    start=time.monotonic()
                    db.execute('DELETE FROM principals WHERE account=%s',(name,))
                    for conn in connections:
                        assert persistent(conn)==403
                    elapsed=time.monotonic()-start
                    assert elapsed<=5 and sockets==[conn.sock for conn in connections[:2]]
                    print(f'revocation: 2 existing and 1 new TLS connections denied in {elapsed:.3f}s')
                    db.execute('INSERT INTO principals VALUES(%s,%s)',(name,tenant))
                for conn in connections:
                    conn.close()
                assert report()['isError'] is False
                assert any(rpc('tools/list')==429 for _ in range(61))
            finally:
                app.terminate()
                log=app.communicate()[1]
                assert b'mcp status=403' in log and b'mcp status=200' in log
                assert b'mcp status=401' in log and b'mcp status=429' in log
                for sensitive in ('Bearer','eyJ',str(tenant),str(other),name,'2026-01-31','sign.key','PRIVATE KEY'):
                    assert sensitive.encode() not in log
        print('TLS, issuer key, audience, recent authentication, rate and audit checks passed')
    finally:
        admin.execute(f'DROP DATABASE {name}')
        admin.execute(f'DROP ROLE IF EXISTS {name}')
