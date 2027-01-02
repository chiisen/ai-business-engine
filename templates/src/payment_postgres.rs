use super::{Attempt, Decision, Event, Notification, Order, decide, next_status, validate};
use crate::api::{Error, Identity, Response, error};
use crate::revenue::{Period, RevenueReport};
use axum::Json;
use axum::http::StatusCode;
use serde_json::json;
use tokio_postgres::Client;

/// PostgreSQL 模擬交易服務。與 SQLite 共用 payment 模組的驗證與狀態判定規則。
pub struct PgApp {
    client: Client,
}

fn authorize<'a>(identity: &'a Identity, op: &str) -> Result<&'a Identity, Error> {
    identity
        .allows(op)
        .then_some(identity)
        .ok_or_else(|| error(StatusCode::FORBIDDEN))
}

fn internal() -> Error {
    error(StatusCode::INTERNAL_SERVER_ERROR)
}

fn date_like(value: &str) -> bool {
    value.len() == 10
        && value.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

async fn save_notification(
    tx: &tokio_postgres::Transaction<'_>,
    tenant: &str,
    e: &Event,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO notifications(tenant_id,event,request_key,occurred_at,outcome) VALUES($1::text::uuid,$2,$3,$4::text::timestamptz,$5)",
        &[&tenant, &e.event, &e.key, &e.time, &e.outcome],
    )
    .await
    .map_err(|_| internal())?;
    Ok(())
}

impl PgApp {
    pub async fn connect(config: &str) -> Result<Self, tokio_postgres::Error> {
        let (client, connection) = config
            .parse::<tokio_postgres::Config>()?
            .connect(tokio_postgres::NoTls)
            .await?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Self { client })
    }

    pub async fn simulate(&mut self, identity: &Identity, e: Event) -> Response {
        self.apply(identity, e, false).await
    }

    pub async fn refund(&mut self, identity: &Identity, e: Event) -> Response {
        self.apply(identity, e, true).await
    }

    async fn apply(&mut self, identity: &Identity, e: Event, refund: bool) -> Response {
        authorize(
            identity,
            if refund {
                "checkout.refund_mock"
            } else {
                "checkout.simulate"
            },
        )?;
        validate(&e)?;
        let sql = |_| internal();
        let conflict = || error(StatusCode::CONFLICT);
        let tx = self.client.transaction().await.map_err(sql)?;
        tx.query_one(
            "SELECT set_config('app.tenant',$1,true)",
            &[&identity.tenant],
        )
        .await
        .map_err(sql)?;
        let tenant = identity.tenant.as_str();
        let owner = identity.owner();
        let kind = if refund { "refunded" } else { "captured" };
        let order = tx
            .query_opt(
                "SELECT amount,status FROM orders WHERE id=$1::text::uuid AND tenant_id=$2::text::uuid AND ($3::text IS NULL OR owner_id::text=$3) AND currency=$4 AND CASE WHEN $5::text ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$' THEN to_char($5::text::timestamptz AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') = $5::text ELSE false END FOR UPDATE",
                &[&e.order, &tenant, &owner, &e.currency, &e.time],
            )
            .await
            .map_err(|_| conflict())?
            .ok_or_else(conflict)?;
        let amount: i64 = order.get(0);
        let status: String = order.get(1);
        let previous: Option<Attempt> = tx
            .query_opt(
                "SELECT order_id::text,kind,amount,currency,state FROM attempts WHERE tenant_id=$1::text::uuid AND request_key=$2",
                &[&tenant, &e.key],
            )
            .await
            .map_err(sql)?
            .map(|row| {
                Ok::<_, tokio_postgres::Error>((
                    row.try_get(0)?,
                    row.try_get(1)?,
                    row.try_get(2)?,
                    row.try_get(3)?,
                    row.try_get(4)?,
                ))
            })
            .transpose()
            .map_err(sql)?;
        let duplicate: Option<Notification> = tx
            .query_opt(
                "SELECT request_key,to_char(occurred_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),outcome FROM notifications WHERE tenant_id=$1::text::uuid AND event=$2",
                &[&tenant, &e.event],
            )
            .await
            .map_err(sql)?
            .map(|row| {
                Ok::<_, tokio_postgres::Error>((
                    row.try_get(0)?,
                    row.try_get(1)?,
                    row.try_get(2)?,
                ))
            })
            .transpose()
            .map_err(sql)?;
        let reserved = if refund && previous.is_none() {
            tx.query_one(
                "SELECT coalesce(sum(amount),0)::bigint FROM attempts WHERE tenant_id=$1::text::uuid AND order_id=$2::text::uuid AND kind='refunded' AND state IN ('success','unknown')",
                &[&tenant, &e.order],
            )
            .await
            .map_err(sql)?
            .get(0)
        } else {
            0
        };
        let decision = decide(
            &e,
            kind,
            Order {
                amount,
                status,
                reserved,
            },
            previous,
            duplicate,
        )?;
        if !matches!(&decision, Decision::Apply) {
            if matches!(&decision, Decision::Late(_)) {
                save_notification(&tx, tenant, &e).await?;
                tx.commit().await.map_err(sql)?;
            }
            return decision.response(&e);
        }
        tx.execute(
            "INSERT INTO attempts(tenant_id,request_key,order_id,kind,amount,currency,state) VALUES($1::text::uuid,$2,$3::text::uuid,$4,$5,$6,$7) ON CONFLICT(tenant_id,request_key) DO UPDATE SET state=excluded.state",
            &[&tenant, &e.key, &e.order, &kind, &e.amount, &e.currency, &e.outcome],
        )
        .await
        .map_err(sql)?;
        save_notification(&tx, tenant, &e).await?;
        let refunded = if refund {
            let done: i64 = tx
                .query_one(
                    "SELECT coalesce(sum(amount),0)::bigint FROM attempts WHERE tenant_id=$1::text::uuid AND order_id=$2::text::uuid AND kind='refunded' AND state='success'",
                    &[&tenant, &e.order],
                )
                .await
                .map_err(sql)?
                .get(0);
            Some(done)
        } else {
            None
        };
        let next = next_status(&e, amount, refunded);
        tx.execute(
            "UPDATE orders SET status=$1 WHERE tenant_id=$2::text::uuid AND id=$3::text::uuid",
            &[&next, &tenant, &e.order],
        )
        .await
        .map_err(sql)?;
        if e.outcome == "success" {
            tx.execute(
                "INSERT INTO ledger(tenant_id,order_id,transaction_id,kind,amount,currency,occurred_at) VALUES($1::text::uuid,$2::text::uuid,$3,$4,$5,$6,$7::text::timestamptz)",
                &[&tenant, &e.order, &e.key, &kind, &e.amount, &e.currency, &e.time],
            )
            .await
            .map_err(sql)?;
        }
        tx.commit().await.map_err(sql)?;
        decision.response(&e)
    }

    pub async fn refund_status(&mut self, identity: &Identity, key: &str) -> Response {
        authorize(identity, "checkout.refund_mock")?;
        if key.is_empty() || key.len() > 128 {
            return Err(error(StatusCode::BAD_REQUEST));
        }
        let sql = |_| internal();
        let tx = self.client.transaction().await.map_err(sql)?;
        tx.query_one(
            "SELECT set_config('app.tenant',$1,true)",
            &[&identity.tenant],
        )
        .await
        .map_err(sql)?;
        let owner = identity.owner();
        let state: Option<String> = tx
            .query_opt(
                "SELECT a.state FROM attempts a JOIN orders o ON o.id=a.order_id AND o.tenant_id=a.tenant_id WHERE a.tenant_id=$1::text::uuid AND ($2::text IS NULL OR o.owner_id::text=$2) AND a.request_key=$3 AND a.kind='refunded'",
                &[&identity.tenant, &owner, &key],
            )
            .await
            .map_err(sql)?
            .map(|row| row.try_get(0))
            .transpose()
            .map_err(sql)?;
        let state = state.ok_or_else(|| error(StatusCode::NOT_FOUND))?;
        tx.commit().await.map_err(sql)?;
        Ok(Json(json!({"state": state})))
    }

    pub async fn report(&mut self, identity: &Identity, p: Period) -> Response {
        authorize(identity, "revenue.read")?;
        let invalid = || error(StatusCode::BAD_REQUEST);
        if p.start.as_str() < "1980-01-01"
            || p.start >= p.end
            || !date_like(&p.start)
            || !date_like(&p.end)
        {
            return Err(invalid());
        }
        let sql = |_| internal();
        let tx = self.client.transaction().await.map_err(sql)?;
        tx.query_one(
            "SELECT set_config('app.tenant',$1,true)",
            &[&identity.tenant],
        )
        .await
        .map_err(sql)?;
        let valid: bool = tx
            .query_one(
                "SELECT ($1::text::date)::text=$1::text AND ($2::text::date)::text=$2::text",
                &[&p.start, &p.end],
            )
            .await
            .map_err(|_| invalid())?
            .get(0);
        if !valid {
            return Err(invalid());
        }
        let owner = identity.owner();
        let rows = tx
            .query(
                "SELECT (l.occurred_at AT TIME ZONE 'Asia/Taipei')::date::text, sum(CASE WHEN l.kind='captured' THEN l.amount ELSE 0 END)::bigint, sum(CASE WHEN l.kind='refunded' THEN l.amount ELSE 0 END)::bigint FROM ledger l JOIN orders o ON o.id=l.order_id AND o.tenant_id=l.tenant_id WHERE l.tenant_id=$1::text::uuid AND ($2::text IS NULL OR o.owner_id::text=$2) AND l.currency='TWD' AND (l.occurred_at AT TIME ZONE 'Asia/Taipei')::date >= $3::text::date AND (l.occurred_at AT TIME ZONE 'Asia/Taipei')::date < $4::text::date GROUP BY 1 ORDER BY 1",
                &[&identity.tenant, &owner, &p.start, &p.end],
            )
            .await
            .map_err(sql)?;
        let mut report = RevenueReport::default();
        for row in rows {
            let day: String = row.try_get(0).map_err(sql)?;
            let captured: i64 = row.try_get(1).map_err(sql)?;
            let refunded: i64 = row.try_get(2).map_err(sql)?;
            report.push_day(day, captured, refunded)?;
        }
        tx.commit().await.map_err(sql)?;
        Ok(Json(report.finish()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::App;
    use crate::open;
    use crate::payment::{Event, refund as sqlite_refund, simulate as sqlite_simulate};
    use axum::extract::{Path, State};
    use serde_json::{Value, json};
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, Mutex};

    const MAIN_TENANT: &str = "00000000-0000-0000-0000-000000000111";
    const FLOW_TENANT: &str = "00000000-0000-0000-0000-000000000112";
    const RACE_TENANT: &str = "00000000-0000-0000-0000-000000000113";
    const ISO_A: &str = "00000000-0000-0000-0000-000000000114";
    const ISO_B: &str = "00000000-0000-0000-0000-000000000115";
    const ROLLBACK_TENANT: &str = "00000000-0000-0000-0000-000000000116";
    const EDGE_TENANT: &str = "00000000-0000-0000-0000-000000000118";

    const MAIN_ORDER: &str = "10000000-0000-4000-8000-000000000111";
    const FLOW_ORDER_B: &str = "10000000-0000-4000-8000-000000000112";
    const FLOW_ORDER_C: &str = "10000000-0000-4000-8000-000000000113";
    const RACE_ORDER: &str = "10000000-0000-4000-8000-000000000114";
    const ISO_ORDER_A: &str = "10000000-0000-4000-8000-000000000115";
    const ISO_ORDER_B: &str = "10000000-0000-4000-8000-000000000116";
    const ROLLBACK_ORDER: &str = "10000000-0000-4000-8000-000000000117";
    const EDGE_ORDER_PAY: &str = "10000000-0000-4000-8000-000000000118";
    const EDGE_ORDER_REFUND: &str = "10000000-0000-4000-8000-000000000119";
    const EDGE_ORDER_LEGACY: &str = "10000000-0000-4000-8000-000000000120";

    fn manager(tenant: &str) -> Identity {
        Identity {
            role: "manager".into(),
            tenant: tenant.into(),
            user: tenant.into(),
        }
    }

    fn sales(tenant: &str) -> Identity {
        Identity {
            role: "sales".into(),
            tenant: tenant.into(),
            user: tenant.into(),
        }
    }

    fn event(order: &str, key: &str, event: &str, amount: i64, outcome: &str, time: &str) -> Event {
        Event {
            order: order.into(),
            key: key.into(),
            event: event.into(),
            amount,
            currency: "TWD".into(),
            outcome: outcome.into(),
            time: time.into(),
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Outcome {
        status: u16,
        body: Value,
    }

    impl Outcome {
        fn from_response(response: Response) -> Self {
            match response {
                Ok(Json(body)) => Self { status: 200, body },
                Err((status, Json(body))) => Self {
                    status: status.as_u16(),
                    body,
                },
            }
        }

        fn ok(body: Value) -> Self {
            Self { status: 200, body }
        }

        fn rejected(status: u16) -> Self {
            Self {
                status,
                body: json!({"error": status}),
            }
        }
    }

    fn sqlite_app() -> App {
        App {
            db: Arc::new(Mutex::new(open(":memory:").unwrap())),
            identity: None,
        }
    }

    fn with_identity(app: &App, identity: &Identity) -> App {
        App {
            db: app.db.clone(),
            identity: Some(identity.clone()),
        }
    }

    enum Backend {
        Sqlite(App),
        Postgres(PgApp),
    }

    fn pg_config() -> String {
        std::env::var("ABE_TEST_PG")
            .expect("ABE_TEST_PG must be set; PostgreSQL service tests cannot be skipped")
    }

    async fn pg_backend() -> Backend {
        Backend::Postgres(
            PgApp::connect(&pg_config())
                .await
                .expect("connect to ABE_TEST_PG"),
        )
    }

    impl Backend {
        async fn simulate(&mut self, identity: &Identity, e: Event) -> Outcome {
            match self {
                Self::Sqlite(app) => {
                    Outcome::from_response(sqlite_simulate(&with_identity(app, identity), e))
                }
                Self::Postgres(app) => Outcome::from_response(app.simulate(identity, e).await),
            }
        }

        async fn refund(&mut self, identity: &Identity, e: Event) -> Outcome {
            match self {
                Self::Sqlite(app) => {
                    Outcome::from_response(sqlite_refund(&with_identity(app, identity), e))
                }
                Self::Postgres(app) => Outcome::from_response(app.refund(identity, e).await),
            }
        }

        async fn refund_status(&mut self, identity: &Identity, key: &str) -> Outcome {
            match self {
                Self::Sqlite(app) => Outcome::from_response(
                    crate::payment::refund_status(
                        State(with_identity(app, identity)),
                        Path(key.to_string()),
                    )
                    .await,
                ),
                Self::Postgres(app) => {
                    Outcome::from_response(app.refund_status(identity, key).await)
                }
            }
        }

        async fn report(&mut self, identity: &Identity, period: Period) -> Outcome {
            match self {
                Self::Sqlite(app) => Outcome::from_response(crate::revenue::report(
                    &with_identity(app, identity),
                    period,
                )),
                Self::Postgres(app) => Outcome::from_response(app.report(identity, period).await),
            }
        }

        async fn add_tenant(&mut self, tenant: &str) {
            match self {
                Self::Sqlite(app) => {
                    app.db
                        .lock()
                        .unwrap()
                        .execute("INSERT OR IGNORE INTO tenants VALUES(?)", [tenant])
                        .unwrap();
                }
                Self::Postgres(app) => {
                    app.client
                        .execute(
                            "INSERT INTO tenants(id) VALUES($1::text::uuid) ON CONFLICT DO NOTHING",
                            &[&tenant],
                        )
                        .await
                        .unwrap();
                }
            }
        }

        async fn add_order(&mut self, tenant: &str, order: &str, amount: i64, created_at: &str) {
            match self {
                Self::Sqlite(app) => {
                    app.db
                        .lock()
                        .unwrap()
                        .execute(
                            "INSERT OR IGNORE INTO orders(id,tenant_id,owner_id,amount,status,created_at) VALUES(?1,?2,?2,?3,'pending',?4)",
                            rusqlite::params![order, tenant, amount, created_at],
                        )
                        .unwrap();
                }
                Self::Postgres(app) => {
                    app.client
                        .execute(
                            "INSERT INTO orders(id,tenant_id,owner_id,amount,currency,status,created_at) VALUES($1::text::uuid,$2::text::uuid,$2::text::uuid,$3,'TWD','pending',$4::text::timestamptz) ON CONFLICT DO NOTHING",
                            &[&order, &tenant, &amount, &created_at],
                        )
                        .await
                        .unwrap();
                }
            }
        }

        async fn seed_legacy(&mut self, tenant: &str, order: &str, key: &str) {
            match self {
                Self::Sqlite(app) => {
                    let db = app.db.lock().unwrap();
                    db.execute(
                        "INSERT INTO attempts VALUES(?1,?2,?3,'captured',1200,'TWD','unknown')",
                        rusqlite::params![tenant, key, order],
                    )
                    .unwrap();
                    db.execute(
                        "UPDATE orders SET status='unknown' WHERE id=?1 AND tenant_id=?2",
                        rusqlite::params![order, tenant],
                    )
                    .unwrap();
                    db.execute(
                        "INSERT INTO notifications(tenant_id,event,request_key) VALUES(?1,?2,?3)",
                        rusqlite::params![tenant, key, key],
                    )
                    .unwrap();
                }
                Self::Postgres(app) => {
                    app.client
                        .execute(
                            "INSERT INTO attempts(tenant_id,request_key,order_id,kind,amount,currency,state) VALUES($1::text::uuid,$2,$3::text::uuid,'captured',1200,'TWD','unknown')",
                            &[&tenant, &key, &order],
                        )
                        .await
                        .unwrap();
                    app.client
                        .execute(
                            "UPDATE orders SET status='unknown' WHERE id=$1::text::uuid AND tenant_id=$2::text::uuid",
                            &[&order, &tenant],
                        )
                        .await
                        .unwrap();
                    app.client
                        .execute(
                            "INSERT INTO notifications(tenant_id,event,request_key) VALUES($1::text::uuid,$2,$3)",
                            &[&tenant, &key, &key],
                        )
                        .await
                        .unwrap();
                }
            }
        }

        async fn fail_ledger_insert(&mut self) {
            match self {
                Self::Sqlite(app) => {
                    app.db
                        .lock()
                        .unwrap()
                        .execute_batch(
                            "CREATE TRIGGER fail_ledger BEFORE INSERT ON ledger BEGIN SELECT RAISE(ABORT,'test'); END;",
                        )
                        .unwrap();
                }
                Self::Postgres(app) => {
                    app.client
                        .batch_execute(
                            "ALTER TABLE ledger ADD CONSTRAINT abe_test_rollback CHECK (transaction_id <> 'rollback-key')",
                        )
                        .await
                        .unwrap();
                }
            }
        }

        async fn clear_ledger_failure(&mut self) {
            match self {
                Self::Sqlite(app) => {
                    app.db
                        .lock()
                        .unwrap()
                        .execute_batch("DROP TRIGGER fail_ledger;")
                        .unwrap();
                }
                Self::Postgres(app) => {
                    app.client
                        .batch_execute("ALTER TABLE ledger DROP CONSTRAINT abe_test_rollback")
                        .await
                        .unwrap();
                }
            }
        }

        async fn snapshot(&mut self, tenant: &str) -> Value {
            match self {
                Self::Sqlite(app) => sqlite_snapshot(app, tenant),
                Self::Postgres(app) => postgres_snapshot(app, tenant).await,
            }
        }
    }

    fn sqlite_snapshot(app: &App, tenant: &str) -> Value {
        let db = app.db.lock().unwrap();
        let mut stmt = db
            .prepare("SELECT id,amount,status,currency,created_at FROM orders WHERE tenant_id=?1 ORDER BY id")
            .unwrap();
        let orders: Vec<Value> = stmt
            .query_map([tenant], |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "amount": row.get::<_, i64>(1)?,
                    "status": row.get::<_, String>(2)?,
                    "currency": row.get::<_, String>(3)?,
                    "created_at": row.get::<_, String>(4)?,
                }))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut stmt = db
            .prepare("SELECT request_key,order_id,kind,amount,currency,state FROM attempts WHERE tenant_id=?1 ORDER BY request_key")
            .unwrap();
        let attempts: Vec<Value> = stmt
            .query_map([tenant], |row| {
                Ok(json!({
                    "request_key": row.get::<_, String>(0)?,
                    "order_id": row.get::<_, String>(1)?,
                    "kind": row.get::<_, String>(2)?,
                    "amount": row.get::<_, i64>(3)?,
                    "currency": row.get::<_, String>(4)?,
                    "state": row.get::<_, String>(5)?,
                }))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut stmt = db
            .prepare("SELECT event,request_key,occurred_at,outcome FROM notifications WHERE tenant_id=?1 ORDER BY event")
            .unwrap();
        let notifications: Vec<Value> = stmt
            .query_map([tenant], |row| {
                Ok(json!({
                    "event": row.get::<_, String>(0)?,
                    "request_key": row.get::<_, String>(1)?,
                    "occurred_at": row.get::<_, Option<String>>(2)?,
                    "outcome": row.get::<_, Option<String>>(3)?,
                }))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut stmt = db
            .prepare("SELECT transaction_id,order_id,kind,amount,currency,occurred_at FROM ledger WHERE tenant_id=?1 ORDER BY transaction_id,kind")
            .unwrap();
        let ledger: Vec<Value> = stmt
            .query_map([tenant], |row| {
                Ok(json!({
                    "transaction_id": row.get::<_, String>(0)?,
                    "order_id": row.get::<_, String>(1)?,
                    "kind": row.get::<_, String>(2)?,
                    "amount": row.get::<_, i64>(3)?,
                    "currency": row.get::<_, String>(4)?,
                    "occurred_at": row.get::<_, String>(5)?,
                }))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        json!({"orders":orders,"attempts":attempts,"notifications":notifications,"ledger":ledger})
    }

    async fn postgres_snapshot(app: &mut PgApp, tenant: &str) -> Value {
        let orders: Vec<Value> = app
            .client
            .query(
                "SELECT id::text,amount,status,currency,to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') FROM orders WHERE tenant_id=$1::text::uuid ORDER BY id",
                &[&tenant],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| {
                json!({
                    "id": row.get::<_, String>(0),
                    "amount": row.get::<_, i64>(1),
                    "status": row.get::<_, String>(2),
                    "currency": row.get::<_, String>(3),
                    "created_at": row.get::<_, String>(4),
                })
            })
            .collect();
        let attempts: Vec<Value> = app
            .client
            .query(
                "SELECT request_key,order_id::text,kind,amount,currency,state FROM attempts WHERE tenant_id=$1::text::uuid ORDER BY request_key",
                &[&tenant],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| {
                json!({
                    "request_key": row.get::<_, String>(0),
                    "order_id": row.get::<_, String>(1),
                    "kind": row.get::<_, String>(2),
                    "amount": row.get::<_, i64>(3),
                    "currency": row.get::<_, String>(4),
                    "state": row.get::<_, String>(5),
                })
            })
            .collect();
        let notifications: Vec<Value> = app
            .client
            .query(
                "SELECT event,request_key,CASE WHEN occurred_at IS NULL THEN NULL ELSE to_char(occurred_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') END,outcome FROM notifications WHERE tenant_id=$1::text::uuid ORDER BY event",
                &[&tenant],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| {
                json!({
                    "event": row.get::<_, String>(0),
                    "request_key": row.get::<_, String>(1),
                    "occurred_at": row.get::<_, Option<String>>(2),
                    "outcome": row.get::<_, Option<String>>(3),
                })
            })
            .collect();
        let ledger: Vec<Value> = app
            .client
            .query(
                "SELECT transaction_id,order_id::text,kind,amount,currency,to_char(occurred_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') FROM ledger WHERE tenant_id=$1::text::uuid ORDER BY transaction_id,kind",
                &[&tenant],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| {
                json!({
                    "transaction_id": row.get::<_, String>(0),
                    "order_id": row.get::<_, String>(1),
                    "kind": row.get::<_, String>(2),
                    "amount": row.get::<_, i64>(3),
                    "currency": row.get::<_, String>(4),
                    "occurred_at": row.get::<_, String>(5),
                })
            })
            .collect();
        json!({"orders":orders,"attempts":attempts,"notifications":notifications,"ledger":ledger})
    }

    fn period() -> Period {
        Period {
            start: "2026-01-31".into(),
            end: "2026-02-02".into(),
        }
    }

    fn cross_month_report() -> Value {
        json!({
            "days": [
                {"day": "2026-01-31", "captured": 1200, "refunded": 0, "net": 1200},
                {"day": "2026-02-01", "captured": 0, "refunded": 300, "net": -300}
            ],
            "net": 900,
            "currency": "TWD"
        })
    }

    #[derive(Debug, PartialEq)]
    struct Equivalence {
        main: Value,
        flow: Value,
        main_report: Value,
        steps: Vec<(String, Outcome)>,
    }

    async fn run_equivalence(backend: &mut Backend) -> Equivalence {
        backend.add_tenant(MAIN_TENANT).await;
        backend.add_tenant(FLOW_TENANT).await;
        backend
            .add_order(MAIN_TENANT, MAIN_ORDER, 1200, "2026-01-31T15:00:00Z")
            .await;
        backend
            .add_order(FLOW_TENANT, FLOW_ORDER_B, 1200, "2026-01-31T15:00:00Z")
            .await;
        backend
            .add_order(FLOW_TENANT, FLOW_ORDER_C, 1200, "2026-01-31T15:00:00Z")
            .await;
        let main = manager(MAIN_TENANT);
        let flow = manager(FLOW_TENANT);
        let mut out = Vec::new();
        macro_rules! step {
            ($label:expr, $call:expr) => {{
                let outcome = $call;
                out.push(($label.to_string(), outcome.clone()));
                outcome
            }};
        }

        let paid = step!(
            "main pay",
            backend
                .simulate(
                    &main,
                    event(
                        MAIN_ORDER,
                        "pay-a",
                        "pay-a",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            paid,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let replay = step!(
            "main pay replay",
            backend
                .simulate(
                    &main,
                    event(
                        MAIN_ORDER,
                        "pay-a",
                        "pay-a",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            replay,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let changed_amount = step!(
            "main pay changed amount",
            backend
                .simulate(
                    &main,
                    event(
                        MAIN_ORDER,
                        "pay-a",
                        "pay-a",
                        1199,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(changed_amount, Outcome::rejected(409));
        let changed_key = step!(
            "main pay changed key",
            backend
                .simulate(
                    &main,
                    event(
                        MAIN_ORDER,
                        "pay-a-other",
                        "pay-a",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(changed_key, Outcome::rejected(409));

        let partial = step!(
            "main refund 300",
            backend
                .refund(
                    &main,
                    event(
                        MAIN_ORDER,
                        "refund-a",
                        "refund-a",
                        300,
                        "success",
                        "2026-01-31T16:01:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            partial,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let partial_replay = step!(
            "main refund replay",
            backend
                .refund(
                    &main,
                    event(
                        MAIN_ORDER,
                        "refund-a",
                        "refund-a",
                        300,
                        "success",
                        "2026-01-31T16:01:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            partial_replay,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let excess = step!(
            "main refund excess",
            backend
                .refund(
                    &main,
                    event(
                        MAIN_ORDER,
                        "excess",
                        "excess",
                        901,
                        "success",
                        "2026-01-31T16:01:00Z"
                    )
                )
                .await
        );
        assert_eq!(excess, Outcome::rejected(409));
        let report = step!(
            "main cross-month report",
            backend.report(&main, period()).await
        );
        assert_eq!(report, Outcome::ok(cross_month_report()));

        let late = step!(
            "main late notification",
            backend
                .simulate(
                    &main,
                    event(
                        MAIN_ORDER,
                        "pay-a",
                        "pay-a-late",
                        1200,
                        "failed",
                        "2026-01-31T15:50:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            late,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let late_replay = step!(
            "main late replay",
            backend
                .simulate(
                    &main,
                    event(
                        MAIN_ORDER,
                        "pay-a",
                        "pay-a-late",
                        1200,
                        "failed",
                        "2026-01-31T15:50:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            late_replay,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let late_conflict = step!(
            "main late conflict",
            backend
                .simulate(
                    &main,
                    event(
                        MAIN_ORDER,
                        "pay-a",
                        "pay-a-late",
                        1200,
                        "success",
                        "2026-01-31T15:50:00Z"
                    )
                )
                .await
        );
        assert_eq!(late_conflict, Outcome::rejected(409));

        let hold = step!(
            "main refund unknown 600",
            backend
                .refund(
                    &main,
                    event(
                        MAIN_ORDER,
                        "hold",
                        "hold",
                        600,
                        "unknown",
                        "2026-01-31T16:02:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            hold,
            Outcome::ok(json!({"state":"unknown","duplicate":false}))
        );
        let blocked = step!(
            "main blocked refund 600",
            backend
                .refund(
                    &main,
                    event(
                        MAIN_ORDER,
                        "blocked",
                        "blocked",
                        600,
                        "success",
                        "2026-01-31T16:03:00Z"
                    )
                )
                .await
        );
        assert_eq!(blocked, Outcome::rejected(409));
        let status_hold = step!(
            "main refund status unknown",
            backend.refund_status(&main, "hold").await
        );
        assert_eq!(status_hold, Outcome::ok(json!({"state":"unknown"})));
        let status_success = step!(
            "main refund status success",
            backend.refund_status(&main, "refund-a").await
        );
        assert_eq!(status_success, Outcome::ok(json!({"state":"success"})));
        let status_missing = step!(
            "main refund status missing",
            backend.refund_status(&main, "missing").await
        );
        assert_eq!(status_missing, Outcome::rejected(404));
        let report_held = step!(
            "main report while held",
            backend.report(&main, period()).await
        );
        assert_eq!(report_held, Outcome::ok(cross_month_report()));
        let resolved = step!(
            "main resolve hold failed",
            backend
                .refund(
                    &main,
                    event(
                        MAIN_ORDER,
                        "hold",
                        "hold-resolved",
                        600,
                        "failed",
                        "2026-01-31T16:04:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            resolved,
            Outcome::ok(json!({"state":"failed","duplicate":false}))
        );
        let report_after_resolve = step!(
            "main report after resolve",
            backend.report(&main, period()).await
        );
        assert_eq!(report_after_resolve, Outcome::ok(cross_month_report()));

        let unknown = step!(
            "flow pay unknown",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_B,
                        "pay-b",
                        "pay-b",
                        1200,
                        "unknown",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            unknown,
            Outcome::ok(json!({"state":"unknown","duplicate":false}))
        );
        let premature_retry = step!(
            "flow retry unknown rejected",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_B,
                        "retry-b",
                        "retry-b",
                        1200,
                        "success",
                        "2026-01-31T16:00:00Z"
                    )
                )
                .await
        );
        assert_eq!(premature_retry, Outcome::rejected(409));
        let confirmed = step!(
            "flow confirm unknown success",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_B,
                        "pay-b",
                        "pay-b-confirm",
                        1200,
                        "success",
                        "2026-01-31T16:01:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            confirmed,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let confirmed_replay = step!(
            "flow confirm replay",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_B,
                        "pay-b",
                        "pay-b-confirm",
                        1200,
                        "success",
                        "2026-01-31T16:01:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            confirmed_replay,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let original_replay = step!(
            "flow original replay",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_B,
                        "pay-b",
                        "pay-b",
                        1200,
                        "unknown",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            original_replay,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let flow_late = step!(
            "flow late notification",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_B,
                        "pay-b",
                        "pay-b-late",
                        1200,
                        "failed",
                        "2026-01-31T15:50:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            flow_late,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let flow_late_conflict = step!(
            "flow late conflict",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_B,
                        "pay-b",
                        "pay-b-late",
                        1200,
                        "success",
                        "2026-01-31T15:50:00Z"
                    )
                )
                .await
        );
        assert_eq!(flow_late_conflict, Outcome::rejected(409));
        let failed = step!(
            "flow payment failed",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_C,
                        "pay-c",
                        "pay-c",
                        1200,
                        "failed",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            failed,
            Outcome::ok(json!({"state":"failed","duplicate":false}))
        );
        let failed_replay = step!(
            "flow payment failed replay",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_C,
                        "pay-c",
                        "pay-c",
                        1200,
                        "failed",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            failed_replay,
            Outcome::ok(json!({"state":"failed","duplicate":true}))
        );
        let invalid_amount = step!(
            "invalid amount",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_C,
                        "zero",
                        "zero",
                        0,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(invalid_amount, Outcome::rejected(409));
        let invalid_outcome = step!(
            "invalid outcome",
            backend
                .simulate(
                    &flow,
                    event(
                        FLOW_ORDER_C,
                        "invalid",
                        "invalid",
                        1200,
                        "pending",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(invalid_outcome, Outcome::rejected(409));

        let main_snapshot = backend.snapshot(MAIN_TENANT).await;
        let flow_snapshot = backend.snapshot(FLOW_TENANT).await;
        assert_eq!(main_snapshot["orders"][0]["status"], "partially_refunded");
        assert_eq!(main_snapshot["ledger"].as_array().unwrap().len(), 2);
        assert_eq!(main_snapshot["attempts"].as_array().unwrap().len(), 3);
        assert_eq!(main_snapshot["notifications"].as_array().unwrap().len(), 5);
        assert_eq!(flow_snapshot["orders"][0]["status"], "paid");
        assert_eq!(flow_snapshot["orders"][1]["status"], "failed");
        assert_eq!(flow_snapshot["ledger"].as_array().unwrap().len(), 1);
        assert_eq!(flow_snapshot["attempts"].as_array().unwrap().len(), 2);
        assert_eq!(flow_snapshot["notifications"].as_array().unwrap().len(), 4);
        Equivalence {
            main: main_snapshot,
            flow: flow_snapshot,
            main_report: report.body,
            steps: out,
        }
    }

    #[tokio::test]
    async fn dual_db_equivalence() {
        let mut sqlite = Backend::Sqlite(sqlite_app());
        let sqlite_result = run_equivalence(&mut sqlite).await;
        let mut postgres = pg_backend().await;
        let postgres_result = run_equivalence(&mut postgres).await;
        assert_eq!(sqlite_result, postgres_result);
        assert_eq!(sqlite_result.main_report, cross_month_report());
    }

    async fn run_edges(backend: &mut Backend) -> Value {
        backend.add_tenant(EDGE_TENANT).await;
        for order in [EDGE_ORDER_PAY, EDGE_ORDER_REFUND, EDGE_ORDER_LEGACY] {
            backend
                .add_order(EDGE_TENANT, order, 1200, "2026-01-31T15:00:00Z")
                .await;
        }
        let identity = manager(EDGE_TENANT);
        let mut out = Vec::new();
        macro_rules! edge {
            ($label:expr, $call:expr) => {{
                let outcome = $call;
                out.push(($label.to_string(), outcome.clone()));
                outcome
            }};
        }

        let paid = edge!(
            "edge pay",
            backend
                .simulate(
                    &identity,
                    event(
                        EDGE_ORDER_PAY,
                        "edge-pay",
                        "edge-pay",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            paid,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let changed_time = edge!(
            "edge pay changed time",
            backend
                .simulate(
                    &identity,
                    event(
                        EDGE_ORDER_PAY,
                        "edge-pay",
                        "edge-pay",
                        1200,
                        "success",
                        "2026-01-31T15:58:00Z"
                    )
                )
                .await
        );
        assert_eq!(changed_time, Outcome::rejected(409));
        let changed_order = edge!(
            "edge pay changed order",
            backend
                .simulate(
                    &identity,
                    event(
                        EDGE_ORDER_REFUND,
                        "edge-pay",
                        "edge-pay",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(changed_order, Outcome::rejected(409));
        let mut changed_currency = event(
            EDGE_ORDER_PAY,
            "edge-pay",
            "edge-pay",
            1200,
            "success",
            "2026-01-31T15:59:00Z",
        );
        changed_currency.currency = "USD".into();
        let changed_currency = edge!(
            "edge pay changed currency",
            backend.simulate(&identity, changed_currency).await
        );
        assert_eq!(changed_currency, Outcome::rejected(409));
        let changed_kind = edge!(
            "edge pay changed kind",
            backend
                .refund(
                    &identity,
                    event(
                        EDGE_ORDER_PAY,
                        "edge-pay",
                        "edge-pay",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(changed_kind, Outcome::rejected(409));

        let refund_paid = edge!(
            "edge refund order pay",
            backend
                .simulate(
                    &identity,
                    event(
                        EDGE_ORDER_REFUND,
                        "edge-refund-pay",
                        "edge-refund-pay",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            refund_paid,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let unknown = edge!(
            "edge refund unknown",
            backend
                .refund(
                    &identity,
                    event(
                        EDGE_ORDER_REFUND,
                        "edge-refund-unknown",
                        "edge-refund-unknown",
                        600,
                        "unknown",
                        "2026-01-31T16:01:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            unknown,
            Outcome::ok(json!({"state":"unknown","duplicate":false}))
        );
        let confirmed = edge!(
            "edge refund confirmed",
            backend
                .refund(
                    &identity,
                    event(
                        EDGE_ORDER_REFUND,
                        "edge-refund-unknown",
                        "edge-refund-confirmed",
                        600,
                        "success",
                        "2026-01-31T16:02:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            confirmed,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let replay_original = edge!(
            "edge refund original replay",
            backend
                .refund(
                    &identity,
                    event(
                        EDGE_ORDER_REFUND,
                        "edge-refund-unknown",
                        "edge-refund-unknown",
                        600,
                        "unknown",
                        "2026-01-31T16:01:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            replay_original,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let late = edge!(
            "edge refund late",
            backend
                .refund(
                    &identity,
                    event(
                        EDGE_ORDER_REFUND,
                        "edge-refund-unknown",
                        "edge-refund-late",
                        600,
                        "failed",
                        "2026-01-31T15:50:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            late,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let late_conflict = edge!(
            "edge refund late conflict",
            backend
                .refund(
                    &identity,
                    event(
                        EDGE_ORDER_REFUND,
                        "edge-refund-unknown",
                        "edge-refund-late",
                        600,
                        "success",
                        "2026-01-31T15:50:00Z"
                    )
                )
                .await
        );
        assert_eq!(late_conflict, Outcome::rejected(409));
        let rest = edge!(
            "edge refund rest",
            backend
                .refund(
                    &identity,
                    event(
                        EDGE_ORDER_REFUND,
                        "edge-refund-rest",
                        "edge-refund-rest",
                        600,
                        "success",
                        "2026-01-31T16:03:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            rest,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );

        backend
            .seed_legacy(EDGE_TENANT, EDGE_ORDER_LEGACY, "edge-legacy")
            .await;
        let legacy = edge!(
            "edge legacy replay",
            backend
                .simulate(
                    &identity,
                    event(
                        EDGE_ORDER_LEGACY,
                        "edge-legacy",
                        "edge-legacy",
                        1200,
                        "unknown",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(legacy, Outcome::rejected(409));
        let verified = edge!(
            "edge legacy verified",
            backend
                .simulate(
                    &identity,
                    event(
                        EDGE_ORDER_LEGACY,
                        "edge-legacy",
                        "edge-legacy-verified",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z"
                    )
                )
                .await
        );
        assert_eq!(
            verified,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let report = edge!("edge report", backend.report(&identity, period()).await);
        assert_eq!(
            report,
            Outcome::ok(json!({
                "days": [
                    {"day": "2026-01-31", "captured": 3600, "refunded": 0, "net": 3600},
                    {"day": "2026-02-01", "captured": 0, "refunded": 1200, "net": -1200}
                ],
                "net": 2400,
                "currency": "TWD"
            }))
        );
        let snapshot = backend.snapshot(EDGE_TENANT).await;
        let orders = snapshot["orders"].as_array().unwrap();
        assert_eq!(orders.len(), 3);
        for (order, expected) in [
            (EDGE_ORDER_PAY, "paid"),
            (EDGE_ORDER_REFUND, "refunded"),
            (EDGE_ORDER_LEGACY, "paid"),
        ] {
            let status = orders.iter().find(|row| row["id"] == order).unwrap()["status"]
                .as_str()
                .unwrap();
            assert_eq!(status, expected);
        }
        assert_eq!(snapshot["ledger"].as_array().unwrap().len(), 5);
        assert_eq!(snapshot["attempts"].as_array().unwrap().len(), 5);
        assert_eq!(snapshot["notifications"].as_array().unwrap().len(), 8);
        json!({
            "steps": out
                .iter()
                .map(|(label, outcome)| {
                    json!({
                        "label": label,
                        "outcome": {"status": outcome.status, "body": &outcome.body}
                    })
                })
                .collect::<Vec<_>>(),
            "snapshot": snapshot,
        })
    }

    #[tokio::test]
    async fn dual_db_edges() {
        let mut sqlite = Backend::Sqlite(sqlite_app());
        let sqlite_result = run_edges(&mut sqlite).await;
        let mut postgres = pg_backend().await;
        let postgres_result = run_edges(&mut postgres).await;
        assert_eq!(sqlite_result, postgres_result);
    }

    async fn run_rollback(backend: &mut Backend) -> Value {
        backend.add_tenant(ROLLBACK_TENANT).await;
        backend
            .add_order(
                ROLLBACK_TENANT,
                ROLLBACK_ORDER,
                1200,
                "2026-01-31T15:00:00Z",
            )
            .await;
        let identity = manager(ROLLBACK_TENANT);
        let e = event(
            ROLLBACK_ORDER,
            "rollback-key",
            "rollback-key",
            1200,
            "success",
            "2026-01-31T15:59:00Z",
        );
        backend.fail_ledger_insert().await;
        let failed = backend.simulate(&identity, e.clone()).await;
        assert_eq!(failed, Outcome::rejected(500));
        let after_failure = backend.snapshot(ROLLBACK_TENANT).await;
        assert_eq!(after_failure["orders"][0]["status"], "pending");
        assert_eq!(after_failure["attempts"], json!([]));
        assert_eq!(after_failure["notifications"], json!([]));
        assert_eq!(after_failure["ledger"], json!([]));
        backend.clear_ledger_failure().await;
        let retried = backend.simulate(&identity, e).await;
        assert_eq!(
            retried,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let after_retry = backend.snapshot(ROLLBACK_TENANT).await;
        assert_eq!(after_retry["orders"][0]["status"], "paid");
        assert_eq!(after_retry["ledger"].as_array().unwrap().len(), 1);
        assert_eq!(after_retry["attempts"].as_array().unwrap().len(), 1);
        assert_eq!(after_retry["notifications"].as_array().unwrap().len(), 1);
        json!({"after_failure": after_failure, "after_retry": after_retry})
    }

    #[tokio::test]
    async fn dual_db_rollback() {
        let mut sqlite = Backend::Sqlite(sqlite_app());
        let sqlite_result = run_rollback(&mut sqlite).await;
        let mut postgres = pg_backend().await;
        let postgres_result = run_rollback(&mut postgres).await;
        assert_eq!(sqlite_result, postgres_result);
    }

    async fn setup_race(backend: &mut Backend) {
        backend.add_tenant(RACE_TENANT).await;
        backend
            .add_order(RACE_TENANT, RACE_ORDER, 1200, "2026-01-31T15:00:00Z")
            .await;
        let identity = manager(RACE_TENANT);
        let paid = backend
            .simulate(
                &identity,
                event(
                    RACE_ORDER,
                    "race-pay",
                    "race-pay",
                    1200,
                    "success",
                    "2026-01-31T15:59:00Z",
                ),
            )
            .await;
        assert_eq!(
            paid,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let partial = backend
            .refund(
                &identity,
                event(
                    RACE_ORDER,
                    "race-refund",
                    "race-refund",
                    300,
                    "success",
                    "2026-01-31T16:01:00Z",
                ),
            )
            .await;
        assert_eq!(
            partial,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        assert_eq!(
            backend.report(&identity, period()).await,
            Outcome::ok(cross_month_report())
        );
        let excess = backend
            .refund(
                &identity,
                event(
                    RACE_ORDER,
                    "race-excess",
                    "race-excess",
                    901,
                    "success",
                    "2026-01-31T16:01:00Z",
                ),
            )
            .await;
        assert_eq!(excess, Outcome::rejected(409));
    }

    fn assert_race_results(results: &[(String, Outcome)]) -> String {
        assert_eq!(results.len(), 2);
        let mut winners = Vec::new();
        for (key, outcome) in results {
            if outcome.status == 200 {
                assert_eq!(
                    outcome,
                    &Outcome::ok(json!({"state":"success","duplicate":false})),
                    "winner {key}"
                );
                winners.push(key.clone());
            } else if outcome.status == 409 {
                assert_eq!(outcome, &Outcome::rejected(409), "loser {key}");
            } else {
                panic!("unexpected concurrent refund status {}", outcome.status);
            }
        }
        assert_eq!(winners.len(), 1, "exactly one refund must succeed");
        assert!(
            results
                .iter()
                .any(|(key, outcome)| key != &winners[0] && outcome.status == 409)
        );
        winners.pop().unwrap()
    }

    fn race_keys(snapshot: &Value) -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        for section in ["attempts", "notifications", "ledger"] {
            for row in snapshot[section].as_array().unwrap() {
                for field in ["request_key", "event", "transaction_id"] {
                    if let Some(key) = row.get(field).and_then(Value::as_str)
                        && matches!(key, "race-one" | "race-two")
                    {
                        keys.insert(key.to_string());
                    }
                }
            }
        }
        keys
    }

    fn normalize_winner(value: &mut Value, winner: &str) {
        match value {
            Value::String(text) if text == "race-one" || text == "race-two" => {
                assert_eq!(text.as_str(), winner, "unexpected race key persisted");
                *text = "race-winner".into();
            }
            Value::Array(items) => items
                .iter_mut()
                .for_each(|item| normalize_winner(item, winner)),
            Value::Object(map) => map
                .values_mut()
                .for_each(|value| normalize_winner(value, winner)),
            _ => {}
        }
    }

    fn sort_snapshot(value: &mut Value) {
        // 兩庫的文字排序規則可能不同；僅在比對前排序測試快照，列與欄位仍逐項比較。
        if let Value::Object(map) = value {
            for key in ["orders", "attempts", "notifications", "ledger"] {
                if let Some(Value::Array(items)) = map.get_mut(key) {
                    items.sort_by_key(|item| item.to_string());
                }
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dual_db_concurrent_refunds() {
        let mut sqlite_backend = Backend::Sqlite(sqlite_app());
        setup_race(&mut sqlite_backend).await;
        let sqlite_app_instance = match &sqlite_backend {
            Backend::Sqlite(app) => app.clone(),
            Backend::Postgres(_) => unreachable!(),
        };
        let sqlite_identity = manager(RACE_TENANT);
        let barrier = Arc::new(Barrier::new(2));
        let handles = ["race-one", "race-two"].map(|key| {
            let app = with_identity(&sqlite_app_instance, &sqlite_identity);
            let ready = barrier.clone();
            std::thread::spawn(move || {
                ready.wait();
                let result = Outcome::from_response(sqlite_refund(
                    &app,
                    event(RACE_ORDER, key, key, 600, "success", "2026-01-31T16:05:00Z"),
                ));
                (key.to_string(), result)
            })
        });
        let sqlite_results: Vec<(String, Outcome)> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();
        let sqlite_winner = assert_race_results(&sqlite_results);
        let sqlite_snapshot = sqlite_backend.snapshot(RACE_TENANT).await;
        let mut sqlite_after = Backend::Sqlite(sqlite_app_instance);
        let sqlite_final_report = sqlite_after.report(&manager(RACE_TENANT), period()).await;

        let mut postgres_backend = pg_backend().await;
        setup_race(&mut postgres_backend).await;
        let identity = manager(RACE_TENANT);
        let first = PgApp::connect(&pg_config()).await.unwrap();
        let second = PgApp::connect(&pg_config()).await.unwrap();
        let ready = Arc::new(AtomicUsize::new(0));
        let spawn =
            |mut app: PgApp, key: &'static str, identity: Identity, ready: Arc<AtomicUsize>| {
                tokio::spawn(async move {
                    ready.fetch_add(1, Ordering::SeqCst);
                    while ready.load(Ordering::SeqCst) < 2 {
                        tokio::task::yield_now().await;
                    }
                    let result = Outcome::from_response(
                        app.refund(
                            &identity,
                            event(RACE_ORDER, key, key, 600, "success", "2026-01-31T16:05:00Z"),
                        )
                        .await,
                    );
                    (key.to_string(), result)
                })
            };
        let first_task = spawn(first, "race-one", identity.clone(), ready.clone());
        let second_task = spawn(second, "race-two", identity, ready);
        let postgres_results = vec![first_task.await.unwrap(), second_task.await.unwrap()];
        let postgres_winner = assert_race_results(&postgres_results);
        let postgres_snapshot = postgres_backend.snapshot(RACE_TENANT).await;
        let postgres_final_report = postgres_backend
            .report(&manager(RACE_TENANT), period())
            .await;
        assert_eq!(
            race_keys(&sqlite_snapshot),
            [sqlite_winner.clone()].into_iter().collect::<BTreeSet<_>>()
        );
        assert_eq!(
            race_keys(&postgres_snapshot),
            [postgres_winner.clone()]
                .into_iter()
                .collect::<BTreeSet<_>>()
        );
        for snapshot in [&sqlite_snapshot, &postgres_snapshot] {
            assert_eq!(snapshot["attempts"].as_array().unwrap().len(), 3);
            assert_eq!(snapshot["notifications"].as_array().unwrap().len(), 3);
            assert_eq!(snapshot["ledger"].as_array().unwrap().len(), 3);
            assert_eq!(snapshot["orders"][0]["status"], "partially_refunded");
        }
        let mut normalized_sqlite = sqlite_snapshot.clone();
        let mut normalized_postgres = postgres_snapshot.clone();
        normalize_winner(&mut normalized_sqlite, &sqlite_winner);
        normalize_winner(&mut normalized_postgres, &postgres_winner);
        sort_snapshot(&mut normalized_sqlite);
        sort_snapshot(&mut normalized_postgres);
        assert_eq!(normalized_sqlite, normalized_postgres);
        assert_eq!(sqlite_final_report, postgres_final_report);
        let refunded: i64 = sqlite_snapshot["ledger"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["kind"] == "refunded")
            .map(|row| row["amount"].as_i64().unwrap())
            .sum();
        assert_eq!(refunded, 900);
        assert_eq!(
            sqlite_final_report,
            Outcome::ok(json!({
                "days": [
                    {"day": "2026-01-31", "captured": 1200, "refunded": 0, "net": 1200},
                    {"day": "2026-02-01", "captured": 0, "refunded": 900, "net": -900}
                ],
                "net": 300,
                "currency": "TWD"
            }))
        );
    }

    #[derive(Debug, PartialEq)]
    struct Isolation {
        a: Value,
        b: Value,
        report_a: Value,
        report_b: Value,
    }

    async fn run_isolation(backend: &mut Backend) -> Isolation {
        backend.add_tenant(ISO_A).await;
        backend.add_tenant(ISO_B).await;
        backend
            .add_order(ISO_A, ISO_ORDER_A, 1200, "2026-01-31T15:00:00Z")
            .await;
        backend
            .add_order(ISO_B, ISO_ORDER_B, 1200, "2026-01-31T15:00:00Z")
            .await;
        let a = manager(ISO_A);
        let b = manager(ISO_B);
        let paid_a = backend
            .simulate(
                &a,
                event(
                    ISO_ORDER_A,
                    "shared",
                    "shared",
                    1200,
                    "success",
                    "2026-01-31T15:59:00Z",
                ),
            )
            .await;
        assert_eq!(
            paid_a,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let cross_order = backend
            .simulate(
                &a,
                event(
                    ISO_ORDER_B,
                    "cross-order",
                    "cross-order",
                    1200,
                    "success",
                    "2026-01-31T15:59:00Z",
                ),
            )
            .await;
        assert_eq!(cross_order, Outcome::rejected(409));
        let cross_refund = backend
            .refund(
                &b,
                event(
                    ISO_ORDER_A,
                    "cross-refund",
                    "cross-refund",
                    300,
                    "success",
                    "2026-01-31T16:01:00Z",
                ),
            )
            .await;
        assert_eq!(cross_refund, Outcome::rejected(409));
        let paid_b = backend
            .simulate(
                &b,
                event(
                    ISO_ORDER_B,
                    "shared",
                    "shared",
                    1200,
                    "success",
                    "2026-01-31T15:59:00Z",
                ),
            )
            .await;
        assert_eq!(
            paid_b,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let replay_b = backend
            .simulate(
                &b,
                event(
                    ISO_ORDER_B,
                    "shared",
                    "shared",
                    1200,
                    "success",
                    "2026-01-31T15:59:00Z",
                ),
            )
            .await;
        assert_eq!(
            replay_b,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let held_a = backend
            .refund(
                &a,
                event(
                    ISO_ORDER_A,
                    "a-refund",
                    "a-refund",
                    300,
                    "unknown",
                    "2026-01-31T16:01:00Z",
                ),
            )
            .await;
        assert_eq!(
            held_a,
            Outcome::ok(json!({"state":"unknown","duplicate":false}))
        );
        let cross_status = backend.refund_status(&b, "a-refund").await;
        assert_eq!(cross_status, Outcome::rejected(404));
        let own_status = backend.refund_status(&a, "a-refund").await;
        assert_eq!(own_status, Outcome::ok(json!({"state":"unknown"})));
        let denied = backend
            .simulate(
                &sales(ISO_A),
                event(
                    ISO_ORDER_A,
                    "sales-denied",
                    "sales-denied",
                    1,
                    "success",
                    "2026-01-31T15:59:00Z",
                ),
            )
            .await;
        assert_eq!(denied, Outcome::rejected(403));
        let report_a = backend.report(&a, period()).await;
        let report_b = backend.report(&b, period()).await;
        let single_payment = json!({
            "days": [{"day": "2026-01-31", "captured": 1200, "refunded": 0, "net": 1200}],
            "net": 1200,
            "currency": "TWD"
        });
        assert_eq!(report_a, Outcome::ok(single_payment.clone()));
        assert_eq!(report_b, Outcome::ok(single_payment));
        let snapshot_a = backend.snapshot(ISO_A).await;
        let snapshot_b = backend.snapshot(ISO_B).await;
        assert_eq!(snapshot_a["orders"][0]["status"], "paid");
        assert_eq!(snapshot_b["orders"][0]["status"], "paid");
        assert_eq!(snapshot_a["attempts"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot_b["attempts"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot_a["ledger"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot_b["ledger"].as_array().unwrap().len(), 1);
        Isolation {
            a: snapshot_a,
            b: snapshot_b,
            report_a: report_a.body,
            report_b: report_b.body,
        }
    }

    #[tokio::test]
    async fn dual_db_tenant_isolation_connection_reuse() {
        let mut sqlite = Backend::Sqlite(sqlite_app());
        let sqlite_result = run_isolation(&mut sqlite).await;
        let mut postgres = pg_backend().await;
        let postgres_result = run_isolation(&mut postgres).await;
        assert_eq!(sqlite_result, postgres_result);
    }

    #[tokio::test]
    async fn dual_db_restricted_role_isolation() {
        let restricted_config = std::env::var("ABE_TEST_PG_RESTRICTED")
            .expect("ABE_TEST_PG_RESTRICTED must be set; RLS tests cannot be skipped");
        let tenant_a = std::env::var("ABE_TEST_RLS_TENANT")
            .expect("ABE_TEST_RLS_TENANT must be set; RLS tests cannot be skipped");
        let tenant_b = std::env::var("ABE_TEST_RLS_TENANT_B")
            .expect("ABE_TEST_RLS_TENANT_B must be set; RLS tests cannot be skipped");
        let order_a = "10000000-0000-4000-8000-0000000001a1";
        let order_b = "10000000-0000-4000-8000-0000000001b1";
        let mut admin = pg_backend().await;
        admin.add_tenant(&tenant_a).await;
        admin.add_tenant(&tenant_b).await;
        admin
            .add_order(&tenant_a, order_a, 1200, "2026-01-31T15:00:00Z")
            .await;
        admin
            .add_order(&tenant_b, order_b, 1200, "2026-01-31T15:00:00Z")
            .await;
        let mut restricted = PgApp::connect(&restricted_config)
            .await
            .expect("connect to ABE_TEST_PG_RESTRICTED");
        let a = manager(&tenant_a);
        let b = manager(&tenant_b);
        let paid = Outcome::from_response(
            restricted
                .simulate(
                    &a,
                    event(
                        order_a,
                        "rls-pay",
                        "rls-pay",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z",
                    ),
                )
                .await,
        );
        assert_eq!(
            paid,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let late = Outcome::from_response(
            restricted
                .simulate(
                    &a,
                    event(
                        order_a,
                        "rls-pay",
                        "rls-pay-late",
                        1200,
                        "failed",
                        "2026-01-31T15:50:00Z",
                    ),
                )
                .await,
        );
        assert_eq!(
            late,
            Outcome::ok(json!({"state":"success","duplicate":true}))
        );
        let refunded = Outcome::from_response(
            restricted
                .refund(
                    &a,
                    event(
                        order_a,
                        "rls-refund",
                        "rls-refund",
                        300,
                        "success",
                        "2026-01-31T16:01:00Z",
                    ),
                )
                .await,
        );
        assert_eq!(
            refunded,
            Outcome::ok(json!({"state":"success","duplicate":false}))
        );
        let cross_pay = Outcome::from_response(
            restricted
                .simulate(
                    &b,
                    event(
                        order_b,
                        "rls-b",
                        "rls-b",
                        1200,
                        "success",
                        "2026-01-31T15:59:00Z",
                    ),
                )
                .await,
        );
        assert_eq!(cross_pay, Outcome::rejected(409));
        let cross_refund = Outcome::from_response(
            restricted
                .refund(
                    &b,
                    event(
                        order_a,
                        "rls-b-refund",
                        "rls-b-refund",
                        300,
                        "success",
                        "2026-01-31T16:01:00Z",
                    ),
                )
                .await,
        );
        assert_eq!(cross_refund, Outcome::rejected(409));
        let cross_order = Outcome::from_response(
            restricted
                .simulate(
                    &a,
                    event(
                        order_b,
                        "rls-cross",
                        "rls-cross",
                        1,
                        "success",
                        "2026-01-31T15:59:00Z",
                    ),
                )
                .await,
        );
        assert_eq!(cross_order, Outcome::rejected(409));
        let b_on_a = Outcome::from_response(
            restricted
                .simulate(
                    &b,
                    event(
                        order_a,
                        "rls-b-a",
                        "rls-b-a",
                        1,
                        "success",
                        "2026-01-31T15:59:00Z",
                    ),
                )
                .await,
        );
        assert_eq!(b_on_a, Outcome::rejected(409));
        let cross_status = Outcome::from_response(restricted.refund_status(&b, "rls-refund").await);
        assert_eq!(cross_status, Outcome::rejected(404));
        let own_status = Outcome::from_response(restricted.refund_status(&a, "rls-refund").await);
        assert_eq!(own_status, Outcome::ok(json!({"state":"success"})));
        let cross_report = Outcome::from_response(restricted.report(&b, period()).await);
        assert_eq!(
            cross_report,
            Outcome::ok(json!({"days":[],"net":0,"currency":"TWD"}))
        );
        let own_report = Outcome::from_response(restricted.report(&a, period()).await);
        assert_eq!(own_report, Outcome::ok(cross_month_report()));
        let snapshot_a = admin.snapshot(&tenant_a).await;
        let snapshot_b = admin.snapshot(&tenant_b).await;
        assert_eq!(snapshot_a["orders"][0]["status"], "partially_refunded");
        assert_eq!(snapshot_a["ledger"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot_a["attempts"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot_a["notifications"].as_array().unwrap().len(), 3);
        assert_eq!(snapshot_b["orders"][0]["status"], "pending");
        assert_eq!(snapshot_b["attempts"], json!([]));
        assert_eq!(snapshot_b["notifications"], json!([]));
        assert_eq!(snapshot_b["ledger"], json!([]));
    }
}
