"""Run against an isolated PostgreSQL test database using psycopg 3.3.11."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sqlite3
import tempfile
from uuid import uuid4

import psycopg
from psycopg import sql

EVENTS = [
    ('00000000-0000-0000-0000-000000000001', '2026-01-31T15:59:00Z', 1200),
    ('00000000-0000-0000-0000-000000000002', '2026-01-31T16:01:00Z', -300),
    ('00000000-0000-0000-0000-000000000003', '2026-02-01T00:00:00Z', 0),
]
EXPECTED = [('2026-01-31',1200),('2026-02-01',-300)]

def compare():
    table = sql.Identifier('parity_' + uuid4().hex)
    with tempfile.TemporaryDirectory() as tmp, psycopg.connect(autocommit=True) as pg:
        path = Path(tmp) / 'test.sqlite'
        db = sqlite3.connect(path)
        db.execute('CREATE TABLE events(id TEXT PRIMARY KEY, at_utc TEXT NOT NULL, amount INTEGER NOT NULL) STRICT')
        pg.execute(sql.SQL('CREATE TABLE {}(id UUID PRIMARY KEY, at_utc TIMESTAMPTZ NOT NULL, amount BIGINT NOT NULL)').format(table))
        try:
            def insert(event):
                with psycopg.connect() as conn:
                    conn.execute(sql.SQL('INSERT INTO {} VALUES (%s,%s,%s) ON CONFLICT DO NOTHING').format(table),event)
                local = sqlite3.connect(path)
                try:
                    with local:
                        local.execute('INSERT INTO events VALUES(?,?,?) ON CONFLICT DO NOTHING',event)
                finally:
                    local.close()
            with ThreadPoolExecutor(4) as pool:
                list(pool.map(insert, EVENTS*2))
            rows = pg.execute(sql.SQL("""SELECT id::text,to_char(at_utc AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"'),amount FROM {} ORDER BY id""").format(table)).fetchall()
            assert rows == db.execute('SELECT * FROM events ORDER BY id').fetchall() == EVENTS
            totals = pg.execute(sql.SQL("""SELECT (at_utc AT TIME ZONE 'Asia/Taipei')::date::text,sum(amount) FROM {} GROUP BY 1 ORDER BY 1""").format(table)).fetchall()
            assert totals == db.execute("SELECT date(at_utc,'+8 hours'),sum(amount) FROM events GROUP BY 1 ORDER BY 1").fetchall() == EXPECTED
            print(pg.info.server_version,sqlite3.sqlite_version,totals)
        finally:
            db.close()
            pg.execute(sql.SQL('DROP TABLE {}').format(table))

if __name__ == '__main__':
    compare()
