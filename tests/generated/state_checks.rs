#[test]
fn follow_up_rules() {
    let conn = open(":memory:").unwrap();
    for tenant in [TENANT_A, TENANT_B] {
        conn.execute("INSERT INTO tenants VALUES(?1)", [tenant])
            .unwrap();
    }
    let db = Arc::new(Mutex::new(conn));
    let manager = app_for(db.clone(), "manager", TENANT_A, USER_A);
    let other = app_for(db.clone(), "manager", TENANT_B, USER_B);
    let sales = app_for(db, "sales", TENANT_A, USER_A);
    let customer = "10000000-0000-0000-0000-000000000001";
    let id = "10000000-0000-0000-0000-000000000002";
    create_record(
        &manager,
        "customers",
        json!({
            "id":customer, "name":"Example", "email":"test@example.invalid", "status":"active"
        }),
    )
    .unwrap();
    let mut record = json!({
        "id":id, "customer_id":customer, "summary":"first",
        "next_follow_up_at":"2026-12-26T00:00:00Z", "created_at":"2026-12-25T00:00:00Z"
    });
    let list = |app| {
        list_records(app, "follow_ups", Filter::default())
            .unwrap()
            .0
    };
    let err = create_record(&other, "follow_ups", record.clone()).unwrap_err();
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(
        err.1.0["error"]
            .as_str()
            .unwrap()
            .starts_with("/entities/1/references")
    );
    assert_eq!(list(&other)["total"], 0);
    record["status"] = json!("closed");
    assert_eq!(
        create_record(&manager, "follow_ups", record.clone())
            .unwrap_err()
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(list(&manager)["total"], 0);
    record.as_object_mut().unwrap().remove("status");
    assert_eq!(
        create_record(&sales, "follow_ups", record).unwrap().0["id"],
        id
    );
    let close = json!({"status":"closed"});
    assert_eq!(
        update_record(&sales, "follow_ups", id, close.clone())
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(list(&manager)["items"][0]["status"], "open");
    update_record(&manager, "follow_ups", id, close).unwrap();
    let before = list(&manager);
    assert_eq!(before["items"][0]["status"], "closed");
    let err = update_record(
        &manager,
        "follow_ups",
        id,
        json!({"status":"open","summary":"changed"}),
    )
    .unwrap_err();
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert!(
        err.1.0["error"]
            .as_str()
            .unwrap()
            .starts_with("/entities/1/state/transitions")
    );
    assert_eq!(list(&manager), before);
}
