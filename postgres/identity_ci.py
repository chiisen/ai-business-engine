"""Build the generated demo with server support, then test on a private Unix socket."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

if os.name != 'posix' or os.geteuid() == 0:
    sys.exit('run as an unprivileged Unix user')

project = Path(sys.argv[1]).resolve()
pg = Path(subprocess.check_output(['pg_config', '--bindir'], text=True).strip())
subprocess.run(['cargo', 'build', '--locked', '--features', 'server',
                '--target-dir', 'identity-target'], cwd=project, check=True)
binary = project / 'identity-target/debug/payment-demo'

# 不沿用其他 CI 工作的資料庫連線設定。私有目錄只允許本機測試帳號進入。
env = {key: value for key, value in os.environ.items() if not key.startswith('PG')}
with tempfile.TemporaryDirectory(prefix='abe-identity-', dir='/tmp') as tmp:
    env.update(PGHOST=tmp, PGDATA=f'{tmp}/data', PGPORT='5432', PGUSER='postgres',
               PGDATABASE='postgres', NO_PROXY='127.0.0.1', no_proxy='127.0.0.1')
    subprocess.run([pg / 'initdb', '-U', 'postgres', '--auth-local=trust',
                    '--auth-host=reject', '--encoding=UTF8', '--locale=C'], env=env, check=True)
    subprocess.run([pg / 'pg_ctl', '-l', f'{tmp}/postgres.log', '-w', 'start',
                    '-o', f"-c listen_addresses='' -k {tmp}"], env=env, check=True)
    try:
        subprocess.run([sys.executable, Path(__file__).with_name('server_check.py'), binary],
                       env=env, check=True, timeout=120)
    finally:
        subprocess.run([pg / 'pg_ctl', '-m', 'fast', '-w', 'stop'], env=env, check=True)
