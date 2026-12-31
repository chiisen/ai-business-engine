#[test]
fn reports_apply_scope_before_grouping() {
    use crate::reports::{ReportQuery, query_report};
    let db = open(":memory:").unwrap();
    for tenant in [TENANT_A, TENANT_B] {
        db.execute("INSERT INTO tenants VALUES(?1)", [tenant])
            .unwrap();
    }
    let db = Arc::new(Mutex::new(db));
    let reader = app_for(db.clone(), "report_reader", TENANT_A, USER_A);
    let manager = app_for(db.clone(), "manager", TENANT_A, USER_A);
    let other = app_for(db.clone(), "manager", TENANT_B, USER_B);
    let report = SPEC["reports"][0]["id"].as_str().unwrap();
    let crm = report == "due";
    let cutoff = "2026-12-27T00:00:00Z";
    let query = || ReportQuery {
        at: crm.then(|| cutoff.to_owned()),
        group: None,
    };
    let rows = || query_report(&reader, report, query()).unwrap().0;
    assert_eq!(rows(), json!({"count":0,"groups":[]}));
    for denied in [
        &manager,
        &app_for(db.clone(), "report_only", TENANT_A, USER_A),
    ] {
        assert_eq!(
            query_report(denied, report, query()).unwrap_err().0,
            StatusCode::FORBIDDEN
        );
    }
    let invalid = ReportQuery {
        at: Some("2026-02-30T00:00:00Z".into()),
        group: None,
    };
    assert_eq!(
        query_report(&reader, report, invalid).unwrap_err().0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        query_report(&reader, "missing", query()).unwrap_err().0,
        StatusCode::NOT_FOUND
    );
    if crm {
        assert_eq!(
            query_report(&reader, report, ReportQuery::default())
                .unwrap_err()
                .0,
            StatusCode::BAD_REQUEST
        );
        for (app, customer) in [(&manager, USER_A), (&other, USER_B)] {
            create_record(app,"customers",json!({"id": customer,"name":"Example","email":"demo@example.invalid","status":"active"})).unwrap();
        }
        let colleague = app_for(db.clone(), "manager", TENANT_A, USER_B);
        for (index, (app, customer, date)) in [
            (&manager, USER_A, "2026-12-26T23:59:59Z"),
            (&manager, USER_A, cutoff),
            (&manager, USER_A, "2026-12-27T00:00:01Z"),
            (&colleague, USER_A, cutoff),
            (&other, USER_B, cutoff),
        ]
        .into_iter()
        .enumerate()
        {
            create_record(
                app,
                "follow_ups",
                json!({
                    "id":sample_value("uuid",index as u32 + 100),"customer_id":customer,
                    "summary":"demo","next_follow_up_at":date,"created_at":cutoff
                }),
            )
            .unwrap();
        }
        assert_eq!(
            rows(),
            json!({"count":2,"groups":[{"key":USER_A,"count":2}]})
        );
    } else {
        for (index, (app, sku, stock)) in [
            (&manager, "a", 4),
            (&manager, "b", 5),
            (&manager, "c", 6),
            (&other, "d", 4),
        ]
        .into_iter()
        .enumerate()
        {
            create_record(
                app,
                "products",
                json!({
                    "id":sample_value("uuid",index as u32 + 100),"sku":sku,"name":"demo",
                    "stock":stock,"low_stock_threshold":5
                }),
            )
            .unwrap();
        }
        assert_eq!(
            rows(),
            json!({"count":2,"groups":[{"key":"a","count":1},{"key":"b","count":1}]})
        );
    }
    for (group, expected) in [("a", if crm { 0 } else { 1 }), ("' OR 1=1 --", 0)] {
        let filter = ReportQuery {
            group: Some(group.to_owned()),
            ..query()
        };
        assert_eq!(
            query_report(&reader, report, filter).unwrap().0["count"],
            expected
        );
    }
}

#[tokio::test]
async fn report_rejects_unknown_query_parameters() {
    use crate::api::router;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let db = open(":memory:").unwrap();
    db.execute("INSERT INTO tenants VALUES(?1)", [TENANT_A])
        .unwrap();
    let app = app_for(Arc::new(Mutex::new(db)), "report_reader", TENANT_A, USER_A);
    let report = SPEC["reports"][0]["id"].as_str().unwrap();
    let crm = report == "due";
    let valid = if crm {
        format!("/reports/{report}?at=2026-12-27T00:00:00Z")
    } else {
        format!("/reports/{report}")
    };
    let get = |path: String| {
        let app = app.clone();
        async move {
            let request = Request::builder()
                .uri(path)
                .method("GET")
                .body(Body::empty())
                .unwrap();
            router(app).oneshot(request).await.unwrap().status()
        }
    };
    assert_eq!(get(valid.clone()).await, StatusCode::OK);
    for unknown in ["sql=SELECT%20*%20FROM%20products", "field=stock"] {
        let separator = if valid.contains('?') { '&' } else { '?' };
        let path = format!("{valid}{separator}{unknown}");
        let status = get(path).await;
        assert!(
            status.is_client_error(),
            "expected 4xx for {unknown}, got {status}"
        );
    }
}
