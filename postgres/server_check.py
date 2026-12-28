"""Integration check for an isolated Unix-socket PostgreSQL test cluster only."""
from pathlib import Path
import json
import os
import socket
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

name='abe_'+uuid.uuid4().hex
binary=Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as tmp, psycopg.connect(autocommit=True) as admin:
    def openssl(*args):
        subprocess.run(['openssl',*args],cwd=tmp,check=True,capture_output=True)
    openssl('req','-x509','-newkey','rsa:2048','-nodes','-keyout','tls.key','-out','tls.crt',
            '-days','1','-subj','/CN=localhost','-addext','subjectAltName=IP:127.0.0.1')
    openssl('genpkey','-algorithm','RSA','-out','sign.key')
    openssl('pkey','-in','sign.key','-pubout','-out','public.pem')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0))
        addr=f'127.0.0.1:{sock.getsockname()[1]}'
    admin.execute(f'CREATE DATABASE {name}')
    try:
        admin.execute(f'CREATE ROLE {name} LOGIN NOSUPERUSER NOBYPASSRLS')
        with psycopg.connect(dbname=name,autocommit=True) as db:
            migrate(db)
            tenant=uuid.uuid4()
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
                 ABE_ISSUER='https://issuer.invalid',ABE_AUDIENCE='business',ABE_SUBJECT='reader',
                 ABE_OIDC_PUBLIC_KEY='public.pem',ABE_PG_SOCKET=os.environ['PGHOST'],
                 ABE_DATABASE=name,ABE_DB_USER=name,ABE_MCP_ORIGIN='https://test.invalid',ABE_MCP_ROLE='manager')
        context=ssl.create_default_context(cafile=str(Path(tmp)/'tls.crt'))
        def status(age=0,aud='business',message=None,origin='https://test.invalid'):
            now=int(time.time())
            token=jwt.encode(dict(iss=env['ABE_ISSUER'],aud=aud,sub='reader',auth_time=now-age,
                                  exp=now+60,scope='revenue.read'),(Path(tmp)/'sign.key').read_bytes(),algorithm='RS256')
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
                assert [t['name'] for t in rpc('tools/list')['tools']]==['get_revenue_report']
                assert rpc('tools/call',dict(name='generate_code'))==403
                args=dict(start='2026-01-31',end='2026-02-02')
                def report(**kwargs):
                    return rpc('tools/call',dict(name='get_revenue_report',arguments=dict(args,**kwargs)))
                assert report(tenant=str(other))==403
                actual=json.loads(report()['content'][0]['text'])
                assert actual['net']==900 and [r['net'] for r in actual['days']]==[1200,-300]
                assert report(start='2026-02-03',end='2026-02-05')==400
                with psycopg.connect(dbname=name,autocommit=True) as db:
                    db.execute('DELETE FROM principals WHERE account=%s',(name,))
                    assert report()==403
                assert any(status()==429 for _ in range(61))
            finally:
                app.terminate()
                log=app.communicate()[1]
                assert b'mcp status=403' in log and b'mcp status=200' in log
                assert b'Bearer' not in log and b'reader' not in log
        print('TLS, issuer key, audience, recent authentication, rate and audit checks passed')
    finally:
        admin.execute(f'DROP DATABASE {name}')
        admin.execute(f'DROP ROLE IF EXISTS {name}')
