"""Run the shared payment service tests against SQLite and an isolated PostgreSQL schema.

Requires a disposable PostgreSQL instance configured through the standard PG*
environment variables (or a local test cluster). No existing database objects
outside the randomly named schema and role created here are modified.
"""
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import platform
import secrets
import shutil
import subprocess
import sys
import tempfile
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import matrix  # noqa: E402

SQLITE_ONLY_TESTS = [
    'checks::payments',
    'checks::refunds',
    'checks::checkout_event_replay',
    'checks::legacy_notification_cannot_be_verified',
]
DUAL_DB_TESTS = [
    'payment::postgres::tests::dual_db_equivalence',
    'payment::postgres::tests::dual_db_edges',
    'payment::postgres::tests::dual_db_rollback',
    'payment::postgres::tests::dual_db_concurrent_refunds',
    'payment::postgres::tests::dual_db_tenant_isolation_connection_reuse',
]
POSTGRES_RESTRICTED_TESTS = [
    'payment::postgres::tests::dual_db_restricted_role_isolation',
]
REQUIRED_TESTS = SQLITE_ONLY_TESTS + DUAL_DB_TESTS + POSTGRES_RESTRICTED_TESTS
TENANT_A = '00000000-0000-0000-0000-0000000000a1'
TENANT_B = '00000000-0000-0000-0000-0000000000b1'


def find_psql():
    configured = os.environ.get('ABE_PSQL')
    if configured:
        return configured
    found = shutil.which('psql')
    if found:
        return found
    pg_config = shutil.which('pg_config')
    if pg_config:
        bindir = subprocess.check_output([pg_config, '--bindir'], text=True).strip()
        candidate = Path(bindir) / ('psql.exe' if os.name == 'nt' else 'psql')
        if candidate.is_file():
            return str(candidate)
    raise RuntimeError('psql not found; set ABE_PSQL or install PostgreSQL client')


def psql_scalar(psql_bin, sql):
    return subprocess.run(
        [psql_bin, '-X', '-A', '-t', '-q', '-v', 'ON_ERROR_STOP=1'],
        input=sql,
        text=True,
        encoding='utf-8',
        capture_output=True,
        check=True,
    ).stdout.strip()


def git_head():
    return subprocess.check_output(
        ['git', 'rev-parse', 'HEAD'], cwd=matrix.ROOT, text=True
    ).strip()


def psql(psql_bin, sql, check=True):
    return subprocess.run(
        [psql_bin, '-X', '-q', '-v', 'ON_ERROR_STOP=1'],
        input=sql,
        text=True,
        encoding='utf-8',
        capture_output=True,
        check=check,
    )


def conninfo(host, port, user, password, database, schema):
    parts = [f'host={host}', f'port={port}', f'user={user}', f'dbname={database}']
    if password:
        parts.append(f'password={password}')
    parts.append(f"options='-c search_path={schema}'")
    return ' '.join(parts)


def setup(psql_bin):
    if not os.environ.get('PGHOST') or not os.environ.get('PGUSER'):
        raise RuntimeError('PGHOST and PGUSER must point to an isolated test PostgreSQL')
    suffix = uuid.uuid4().hex[:12]
    schema = f'abe_dual_{suffix}'
    role = f'abe_dual_{suffix}_a'
    password = secrets.token_hex(12)
    migrations = ''.join(
        (matrix.ROOT / 'postgres' / name).read_text(encoding='utf8')
        for name in ('001.sql', '002.sql', '003.sql')
    )
    sql = f'''
CREATE SCHEMA "{schema}";
SET search_path TO "{schema}";
{migrations}
INSERT INTO tenants(id) VALUES ('{TENANT_A}');
CREATE ROLE "{role}" LOGIN PASSWORD '{password}' NOSUPERUSER NOBYPASSRLS;
GRANT USAGE ON SCHEMA "{schema}" TO "{role}";
GRANT SELECT, INSERT, UPDATE ON orders, attempts, notifications, ledger TO "{role}";
GRANT SELECT ON principals TO "{role}";
INSERT INTO principals(account, tenant_id) VALUES ('{role}', '{TENANT_A}');
'''
    psql(psql_bin, sql)
    host = os.environ['PGHOST']
    port = os.environ.get('PGPORT', '5432')
    database = os.environ.get('PGDATABASE', 'postgres')
    admin_user = os.environ['PGUSER']
    admin_password = os.environ.get('PGPASSWORD', '')
    return {
        'schema': schema,
        'role': role,
        'admin': conninfo(host, port, admin_user, admin_password, database, schema),
        'restricted': conninfo(host, port, role, password, database, schema),
    }


def cleanup(psql_bin, schema, role):
    return psql(
        psql_bin,
        f'DROP SCHEMA IF EXISTS "{schema}" CASCADE;\nDROP ROLE IF EXISTS "{role}";\n',
        check=False,
    )


def run_tests(connection):
    spec = json.loads((matrix.ROOT / 'examples' / 'payment-demo.json').read_text(encoding='utf8'))
    subprocess.run(['cargo', 'build', '--locked'], cwd=matrix.ROOT, check=True)
    with tempfile.TemporaryDirectory() as work, tempfile.TemporaryDirectory() as isolated:
        exported = matrix.generate(Path(work), spec)
        app = Path(isolated) / 'app'
        shutil.copytree(exported, app)
        env = os.environ.copy()
        env.update({
            'ABE_TEST_PG': connection['admin'],
            'ABE_TEST_PG_RESTRICTED': connection['restricted'],
            'ABE_TEST_RLS_TENANT': TENANT_A,
            'ABE_TEST_RLS_TENANT_B': TENANT_B,
            'CARGO_TERM_COLOR': 'never',
        })
        result = subprocess.run(
            [
                'cargo',
                'test',
                '--locked',
                '--features',
                'postgres',
                '--lib',
                '--',
                '--test-threads=1',
            ],
            cwd=app,
            env=env,
            text=True,
            encoding='utf-8',
            errors='replace',
            capture_output=True,
            timeout=900,
        )
        if result.returncode != 0:
            stdout_tail = result.stdout[-8000:]
            stderr_tail = result.stderr[-3000:]
            raise RuntimeError(
                f'cargo test failed (exit {result.returncode})\n'
                f'--- stdout ---\n{stdout_tail}\n--- stderr ---\n{stderr_tail}'
            )
        passed = set()
        ignored = set()
        for raw in result.stdout.splitlines():
            line = raw.strip()
            if line.startswith('test ') and line.endswith(' ... ok'):
                passed.add(line[5:-7].strip())
            elif line.startswith('test ') and line.endswith(' ... ignored'):
                ignored.add(line[5:-9].strip())
        missing = [name for name in REQUIRED_TESTS if name not in passed]
        if missing:
            raise RuntimeError(f'required tests did not run and pass: {missing}')
        if ignored:
            raise RuntimeError(f'ignored tests are not accepted: {sorted(ignored)}')
        return sorted(name for name in passed if name in REQUIRED_TESTS)


def main():
    psql_bin = find_psql()
    connection = setup(psql_bin)
    try:
        postgresql_version = psql_scalar(
            psql_bin, "SELECT current_setting('server_version');"
        )
        tests = run_tests(connection)
    except Exception:
        cleanup(psql_bin, connection['schema'], connection['role'])
        raise
    cleaned = cleanup(psql_bin, connection['schema'], connection['role'])
    if cleaned.returncode != 0:
        raise RuntimeError('failed to remove disposable schema and role: ' + cleaned.stderr)
    print(json.dumps({
        'database': ['sqlite', 'postgresql'],
        'postgresql_version': postgresql_version,
        'git_head': git_head(),
        'platform': platform.platform(),
        'timestamp_utc': datetime.now(timezone.utc).isoformat(timespec='seconds'),
        'test_groups': {
            'sqlite_only': SQLITE_ONLY_TESTS,
            'dual_database': DUAL_DB_TESTS,
            'postgresql_restricted_role': POSTGRES_RESTRICTED_TESTS,
        },
        'tests': tests,
        'result': 'passed',
    }, ensure_ascii=False), flush=True)


if __name__ == '__main__':
    main()
