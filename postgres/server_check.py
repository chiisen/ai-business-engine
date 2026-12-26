"""Integration check for an isolated Unix-socket PostgreSQL test cluster only."""
from pathlib import Path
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
            db.execute(f'GRANT SELECT ON principals,ledger TO {name}')
        env=dict(os.environ,ABE_LISTEN=addr,ABE_TLS_CERT='tls.crt',ABE_TLS_KEY='tls.key',
                 ABE_ISSUER='https://issuer.invalid',ABE_AUDIENCE='business',ABE_SUBJECT='reader',
                 ABE_OIDC_PUBLIC_KEY='public.pem',ABE_PG_SOCKET=os.environ['PGHOST'],
                 ABE_DATABASE=name,ABE_DB_USER=name)
        context=ssl.create_default_context(cafile=str(Path(tmp)/'tls.crt'))
        def status(age=0,aud='business'):
            now=int(time.time())
            token=jwt.encode(dict(iss=env['ABE_ISSUER'],aud=aud,sub='reader',auth_time=now-age,
                                  exp=now+60,scope='revenue.read'),(Path(tmp)/'sign.key').read_bytes(),algorithm='RS256')
            req=urllib.request.Request('https://'+addr+'/revenue',headers={'Authorization':'Bearer '+token})
            try:
                with urllib.request.urlopen(req,context=context,timeout=3) as response:
                    return response.status
            except urllib.error.HTTPError as e:
                return e.code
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
                assert any(status()==429 for _ in range(61))
            finally:
                app.terminate()
                log=app.communicate()[1]
                assert b'Bearer' not in log and b'reader' not in log
        print('TLS, issuer key, audience, recent authentication, rate and audit checks passed')
    finally:
        admin.execute(f'DROP DATABASE {name}')
        admin.execute(f'DROP ROLE IF EXISTS {name}')
