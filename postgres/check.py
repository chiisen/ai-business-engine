"""Disposable schema and no-login roles. Requires a dedicated test cluster."""
from pathlib import Path
from uuid import uuid4
import sqlite3
import tempfile
import psycopg
from psycopg import sql
from transfer import migrate,transfer

root=Path(__file__).resolve().parents[1]
schema='abe_'+uuid4().hex
accounts=[schema+'_a',schema+'_b']
ids=[str(uuid4()),str(uuid4())]
with tempfile.TemporaryDirectory() as tmp, psycopg.connect(autocommit=True) as pg:
    path=Path(tmp)/'orders.sqlite'
    db=sqlite3.connect(path)
    db.executescript('''
    CREATE TABLE tenants(id TEXT PRIMARY KEY) STRICT;
    CREATE TABLE orders(id TEXT PRIMARY KEY,tenant_id TEXT,owner_id TEXT,amount INTEGER,currency TEXT,status TEXT,created_at TEXT) STRICT;
    ''')
    for name in ['ledger','attempts']:
        db.executescript((root/'templates'/f'{name}.sql').read_text())
    for key in ids:
        db.execute("INSERT INTO tenants VALUES(?)",(key,))
        db.execute("INSERT INTO orders VALUES(?,?,?,1200,'TWD','partially_refunded','2026-01-31T15:59:00Z')",(key,key,key))
        for kind,value,time in [('captured',1200,'2026-01-31T15:59:00Z'),('refunded',300,'2026-01-31T16:01:00Z')]:
            db.execute("INSERT INTO ledger VALUES(?,?,?,?,?,'TWD',?)",(key,key,kind,kind,value,time))
        db.execute("INSERT INTO attempts VALUES(?,'captured',?,'captured',1200,'TWD','success')",(key,key))
        db.execute("INSERT INTO notifications VALUES(?,'legacy','captured')",(key,))
    db.commit()
    pg.execute(sql.SQL('CREATE SCHEMA {}').format(sql.Identifier(schema)))
    try:
        pg.execute(sql.SQL('SET search_path TO {}').format(sql.Identifier(schema)))
        migrate(pg)
        migrate(pg)
        pg.execute("ALTER TABLE ledger ADD CHECK(amount<1000)")
        try:
            transfer(path,Path(tmp)/'failed.sqlite',pg)
            raise AssertionError('expected rejection')
        except psycopg.errors.CheckViolation:
            assert pg.execute('SELECT count(*) FROM orders').fetchone()==(0,)
            assert db.execute('SELECT count(*) FROM orders').fetchone()==(2,)
        pg.execute('ALTER TABLE ledger DROP CONSTRAINT ledger_amount_check1')
        with pg.transaction(force_rollback=True):
            transfer(path,Path(tmp)/'legacy.sqlite',pg)
            assert pg.execute('SELECT DISTINCT occurred_at,outcome FROM notifications').fetchall()==[(None,None)]
        db.executescript((root/'templates/notification_events.sql').read_text())
        db.execute("INSERT INTO notifications VALUES(?,'verified','captured','2026-02-01T00:00:01Z','failed')",(ids[0],))
        db.commit()
        transfer(path,Path(tmp)/'backup.sqlite',pg)
        assert pg.execute("""SELECT DISTINCT event,to_char(occurred_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS"Z"'),outcome
            FROM notifications ORDER BY event""").fetchall()==[('legacy',None,None),('verified','2026-02-01T00:00:01Z','failed')]
        for account,key in zip(accounts,ids):
            pg.execute(f'CREATE ROLE {account} NOLOGIN NOSUPERUSER NOBYPASSRLS')
            pg.execute(f'GRANT USAGE ON SCHEMA {schema} TO {account}')
            pg.execute(f'GRANT SELECT ON principals,orders,ledger TO {account}')
            pg.execute('INSERT INTO principals VALUES(%s,%s)',(account,key))
        for account,key in zip(accounts,ids):
            with pg.transaction():
                pg.execute(f'SET LOCAL ROLE {account}')
                assert not pg.execute('SELECT * FROM orders').fetchall()
                for tenant in ids:
                    pg.execute("SELECT set_config('app.tenant',%s,true)",(tenant,))
                    rows=pg.execute('SELECT id::text FROM orders').fetchall()
                    assert rows==([(key,)] if key==tenant else [])
                    report=pg.execute("""SELECT (occurred_at AT TIME ZONE 'Asia/Taipei')::date::text,
                        sum(CASE kind WHEN 'captured' THEN amount ELSE -amount END)
                        FROM ledger GROUP BY 1 ORDER BY 1""").fetchall()
                    assert report==([('2026-01-31',1200),('2026-02-01',-300)] if key==tenant else [])
        print('Rollback, backup, retry, tenant isolation and connection reuse passed')
    finally:
        db.close()
        pg.execute(f'DROP SCHEMA {schema} CASCADE')
        for account in accounts:
            pg.execute(f'DROP ROLE IF EXISTS {account}')
