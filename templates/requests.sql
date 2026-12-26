CREATE TABLE refund_requests(
 tenant_id TEXT NOT NULL,
 request_key TEXT NOT NULL,
 transaction_id TEXT NOT NULL,
 amount INTEGER NOT NULL CHECK(amount>0),
 currency TEXT NOT NULL,
 applicant TEXT NOT NULL,
 reviewer TEXT,
 expires INTEGER NOT NULL,
 status TEXT NOT NULL CHECK(status IN ('pending','approved','rejected','expired')),
 PRIMARY KEY(tenant_id,request_key),
 FOREIGN KEY(tenant_id,transaction_id) REFERENCES attempts(tenant_id,request_key),
 CHECK(reviewer IS NULL OR reviewer<>applicant)
) STRICT;
CREATE TABLE refund_audit(
 tenant_id TEXT NOT NULL, request_key TEXT NOT NULL, actor TEXT NOT NULL,
 action TEXT NOT NULL, occurred INTEGER DEFAULT(unixepoch())
) STRICT;
CREATE TRIGGER immutable_request BEFORE UPDATE OF amount,currency,transaction_id,expires,applicant,tenant_id,request_key ON refund_requests
BEGIN SELECT RAISE(ABORT,'submit a new request'); END;
CREATE TRIGGER record_request AFTER INSERT ON refund_requests
BEGIN INSERT INTO refund_audit(tenant_id,request_key,actor,action) VALUES(NEW.tenant_id,NEW.request_key,NEW.applicant,NEW.status); END;
CREATE TRIGGER record_review AFTER UPDATE OF status ON refund_requests
BEGIN INSERT INTO refund_audit(tenant_id,request_key,actor,action) VALUES(NEW.tenant_id,NEW.request_key,coalesce(NEW.reviewer,'system'),NEW.status); END;
