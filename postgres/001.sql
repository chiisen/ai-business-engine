CREATE TABLE tenants(id uuid PRIMARY KEY);
CREATE TABLE orders(
 id uuid PRIMARY KEY,
 tenant_id uuid NOT NULL REFERENCES tenants(id),
 owner_id uuid NOT NULL,
 amount bigint NOT NULL CHECK(amount>=0),
 currency text NOT NULL CHECK(currency ~ '^[A-Z]{3}$'),
 status text NOT NULL CHECK(status IN ('pending','paid','unknown','failed','partially_refunded','refunded')),
 created_at timestamptz NOT NULL,
 UNIQUE(tenant_id,id)
);
CREATE TABLE ledger(
 tenant_id uuid NOT NULL,
 order_id uuid NOT NULL,
 transaction_id text NOT NULL,
 kind text NOT NULL CHECK(kind IN ('captured','refunded')),
 amount bigint NOT NULL CHECK(amount>0),
 currency text NOT NULL,
 occurred_at timestamptz NOT NULL,
 PRIMARY KEY(tenant_id,transaction_id,kind),
 FOREIGN KEY(tenant_id,order_id) REFERENCES orders(tenant_id,id)
);
CREATE TABLE attempts(
 tenant_id uuid NOT NULL,
 request_key text NOT NULL,
 order_id uuid NOT NULL,
 kind text NOT NULL CHECK(kind IN ('captured','refunded')),
 amount bigint NOT NULL CHECK(amount>0),
 currency text NOT NULL,
 state text NOT NULL CHECK(state IN ('success','failed','unknown')),
 PRIMARY KEY(tenant_id,request_key),
 FOREIGN KEY(tenant_id,order_id) REFERENCES orders(tenant_id,id)
);
CREATE TABLE notifications(
 tenant_id uuid NOT NULL,
 event text NOT NULL,
 request_key text NOT NULL,
 PRIMARY KEY(tenant_id,event),
 FOREIGN KEY(tenant_id,request_key) REFERENCES attempts(tenant_id,request_key)
);
