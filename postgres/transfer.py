"""Offline, one-way import into an empty, migrated PostgreSQL schema."""
from pathlib import Path
import sqlite3
import sys
import psycopg
from psycopg import sql

TABLES = {
    'tenants':'id',
    'orders':'id,tenant_id,owner_id,amount,currency,status,created_at',
    'ledger':'tenant_id,order_id,transaction_id,kind,amount,currency,occurred_at',
    'attempts':'tenant_id,request_key,order_id,kind,amount,currency,state',
    'notifications':'tenant_id,event,request_key,occurred_at,outcome',
}

def migrate(pg):
    with pg.transaction():
        pg.execute('CREATE TABLE IF NOT EXISTS schema_versions(version text PRIMARY KEY)')
        pg.execute('LOCK TABLE schema_versions IN EXCLUSIVE MODE')
        for path in sorted(Path(__file__).parent.glob('[0-9][0-9][0-9].sql')):
            if pg.execute('INSERT INTO schema_versions VALUES(%s) ON CONFLICT DO NOTHING RETURNING version',
                          (path.stem,)).fetchone():
                pg.execute(path.read_text(encoding='utf8'))

def transfer(source,backup,pg):
    with backup.open('xb'):
        pass
    uri=source.resolve().as_uri()
    guard=sqlite3.connect(uri+'?mode=rw',uri=True)
    reader=sqlite3.connect(uri+'?mode=ro',uri=True)
    snapshot=sqlite3.connect(backup)
    try:
        guard.execute('BEGIN IMMEDIATE')
        reader.backup(snapshot)
        if snapshot.execute('PRAGMA integrity_check').fetchone()!=('ok',) or snapshot.execute('PRAGMA foreign_key_check').fetchone():
            raise ValueError('invalid SQLite snapshot')
        with pg.transaction():
            for table,columns in TABLES.items():
                if pg.execute(f'SELECT 1 FROM {table} LIMIT 1').fetchone():
                    raise ValueError('destination must be empty')
                names=columns.split(',')
                actual={c[1] for c in snapshot.execute(f'PRAGMA table_info({table})')}
                if table=='notifications' and actual==set(names[:-2]):
                    columns=','.join(names[:-2])
                elif set(names)!=actual:
                    raise ValueError('unsupported source schema')
                with pg.cursor().copy(sql.SQL(f'COPY {table} ({columns}) FROM STDIN')) as copy:
                    for row in snapshot.execute(f'SELECT {columns} FROM {table}'):
                        copy.write_row(row)
                query=f'SELECT count(*) FROM {table}'
                if 'amount' in names:
                    query=f'SELECT currency,count(*),sum(amount) FROM {table} GROUP BY currency ORDER BY currency'
                if snapshot.execute(query).fetchall()!=pg.execute(query).fetchall():
                    raise ValueError('verification failed')
    finally:
        snapshot.close()
        reader.close()
        guard.close()

if __name__=='__main__':
    with psycopg.connect(autocommit=True) as pg:
        migrate(pg)
        transfer(Path(sys.argv[1]),Path(sys.argv[2]),pg)
