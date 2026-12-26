CREATE TABLE attempts(
 tenant_id TEXT NOT NULL REFERENCES tenants(id),
 request_key TEXT NOT NULL,
 order_id TEXT NOT NULL REFERENCES orders(id),
 kind TEXT NOT NULL CHECK(kind IN ('captured','refunded')),
 amount INTEGER NOT NULL CHECK(amount>0),
 currency TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('success','failed','unknown')),
 PRIMARY KEY(tenant_id,request_key)
) STRICT;
CREATE TABLE notifications(
 tenant_id TEXT NOT NULL,
 event TEXT NOT NULL,
 request_key TEXT NOT NULL,
 PRIMARY KEY(tenant_id,event),
 FOREIGN KEY(tenant_id,request_key) REFERENCES attempts(tenant_id,request_key)
) STRICT;
