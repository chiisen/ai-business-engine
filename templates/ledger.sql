CREATE TABLE ledger(
 tenant_id TEXT NOT NULL REFERENCES tenants(id),
 order_id TEXT NOT NULL REFERENCES orders(id),
 transaction_id TEXT NOT NULL,
 kind TEXT NOT NULL CHECK(kind IN ('captured','refunded')),
 amount INTEGER NOT NULL CHECK(amount>0),
 currency TEXT NOT NULL,
 occurred_at TEXT NOT NULL CHECK(strftime('%Y-%m-%dT%H:%M:%SZ',occurred_at,'+0 days') IS occurred_at),
 PRIMARY KEY(tenant_id,transaction_id,kind)
) STRICT;
CREATE INDEX ledger_period ON ledger(tenant_id,currency,occurred_at);
