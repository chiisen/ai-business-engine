CREATE INDEX ledger_period ON ledger(tenant_id,currency,occurred_at);
CREATE TABLE principals(account name PRIMARY KEY, tenant_id uuid NOT NULL REFERENCES tenants(id));
ALTER TABLE principals ENABLE ROW LEVEL SECURITY;
CREATE POLICY self ON principals FOR SELECT USING (account=current_user);
DO $$
DECLARE t text;
BEGIN
 FOR t IN SELECT unnest(ARRAY['orders','ledger','attempts','notifications']) LOOP
    EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY',t);
    EXECUTE format('CREATE POLICY scoped ON %I USING (
       tenant_id = nullif(current_setting(''app.tenant'',true),'''')::uuid AND
       tenant_id = (SELECT tenant_id FROM principals WHERE account=current_user)
    )',t);
 END LOOP;
END $$;
