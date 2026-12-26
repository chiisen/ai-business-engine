use business_engine::parse;
use rusqlite::{Connection, TransactionBehavior, params};
use std::{path::Path, sync::Arc, thread};

fn setup(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn.execute_batch(
        "CREATE TABLE resources(
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            duration_minutes INTEGER NOT NULL CHECK(duration_minutes > 0)
        ) STRICT;
        CREATE TABLE bookings(
            id TEXT PRIMARY KEY,
            resource_id TEXT NOT NULL REFERENCES resources(id),
            start_at TEXT NOT NULL,
            end_at TEXT NOT NULL,
            status TEXT NOT NULL CHECK(status IN ('booked','cancelled')),
            CHECK(start_at < end_at)
        ) STRICT;",
    )
    .unwrap();
    conn.execute("INSERT INTO resources VALUES('r1','會議室 A',60)", [])
        .unwrap();
}

fn book(path: &Path, id: &str, resource: &str, start: &str, end: &str) -> Result<(), String> {
    if start >= end {
        return Err("invalid range".into());
    }
    let mut conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let overlap: i64 = tx
        .query_row(
            "SELECT count(*) FROM bookings WHERE resource_id=?1 AND status='booked' AND start_at < ?3 AND end_at > ?2",
            params![resource, start, end],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if overlap > 0 {
        return Err("slot conflict".into());
    }
    tx.execute(
        "INSERT INTO bookings VALUES(?1,?2,?3,?4,'booked')",
        params![id, resource, start, end],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn reschedule(path: &Path, id: &str, new_start: &str, new_end: &str) -> Result<(), String> {
    let mut conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let resource: String = tx
        .query_row(
            "SELECT resource_id FROM bookings WHERE id=?1 AND status='booked'",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let overlap: i64 = tx
        .query_row(
            "SELECT count(*) FROM bookings WHERE resource_id=?1 AND id != ?2 AND status='booked' AND start_at < ?4 AND end_at > ?3",
            params![resource, id, new_start, new_end],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if overlap > 0 {
        return Err("slot conflict".into());
    }
    tx.execute(
        "UPDATE bookings SET start_at=?2, end_at=?3 WHERE id=?1",
        params![id, new_start, new_end],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

#[test]
fn booking_conflict_concurrency_and_day_boundary() {
    let spec = parse(include_str!("../examples/booking.json")).unwrap();
    assert_eq!(spec["project"], "booking-app");
    assert_eq!(spec["timezone"], "Asia/Taipei");

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(dir.path().join("booking.sqlite"));
    setup(&db);

    // Cross-day UTC boundary (2026-01-31T15:30Z -> 16:30Z crosses Taipei midnight)
    book(
        &db,
        "b1",
        "r1",
        "2026-01-31T15:30:00Z",
        "2026-01-31T16:30:00Z",
    )
    .unwrap();
    // Adjacent slot allowed (starts exactly when b1 ends)
    book(
        &db,
        "b2",
        "r1",
        "2026-01-31T16:30:00Z",
        "2026-01-31T17:30:00Z",
    )
    .unwrap();
    // Overlapping slot rejected
    assert!(
        book(
            &db,
            "b-dup",
            "r1",
            "2026-01-31T16:00:00Z",
            "2026-01-31T17:00:00Z"
        )
        .is_err()
    );

    // Failed reschedule preserves original b2 range
    assert!(reschedule(&db, "b2", "2026-01-31T16:00:00Z", "2026-01-31T17:00:00Z").is_err());
    let c = Connection::open(&*db).unwrap();
    let (s, e): (String, String) = c
        .query_row(
            "SELECT start_at, end_at FROM bookings WHERE id='b2'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (s.as_str(), e.as_str()),
        ("2026-01-31T16:30:00Z", "2026-01-31T17:30:00Z")
    );
    // Cancel frees slot
    c.execute("UPDATE bookings SET status='cancelled' WHERE id='b2'", [])
        .unwrap();
    drop(c);

    // Concurrent booking of the freed slot: exactly 1 succeeds!
    let d1 = db.clone();
    let d2 = db.clone();
    let t1 = thread::spawn(move || {
        book(
            &d1,
            "bc1",
            "r1",
            "2026-01-31T16:30:00Z",
            "2026-01-31T17:30:00Z",
        )
    });
    let t2 = thread::spawn(move || {
        book(
            &d2,
            "bc2",
            "r1",
            "2026-01-31T16:30:00Z",
            "2026-01-31T17:30:00Z",
        )
    });
    let results = [t1.join().unwrap(), t2.join().unwrap()];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
}
