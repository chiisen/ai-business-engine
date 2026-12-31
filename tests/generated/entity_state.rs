use super::*;

#[test]
fn generated_entity_state() -> Result<()> {
    for source in [
        include_str!("../../examples/booking.json"),
        include_str!("../../examples/crm.json"),
        include_str!("../../examples/erp.json"),
        include_str!("../../examples/hr.json"),
        include_str!("../../examples/inventory.json"),
        include_str!("../../examples/payment-demo.json"),
    ] {
        business_engine::parse(source)?;
    }
    let mut spec = business_engine::parse(include_str!("../../examples/crm.json"))?;
    spec["project"] = json!("contact-tracker");
    spec["entities"][1]["fields"]["status"] = json!("string");
    spec["entities"][1]["state"] = json!({
        "field":"status", "initial":"open", "transitions":{"open":["closed"]}
    });
    business_engine::validate(&spec)?;
    for (path, value) in [
        ("/entities/1/state/field", "customer_id"),
        ("/entities/1/references/customer_id", "missing.id"),
        ("/roles/sales/allow/0", "customers.unknown"),
    ] {
        let mut invalid = spec.clone();
        *invalid.pointer_mut(path).unwrap() = json!(value);
        assert!(
            business_engine::validate(&invalid)
                .unwrap_err()
                .starts_with(path)
        );
    }
    check_generated(&spec, include_str!("state_checks.rs"))
}

#[test]
fn generated_entity_reports() -> Result<()> {
    for source in [
        include_str!("../../examples/crm.json"),
        include_str!("../../examples/inventory.json"),
    ] {
        let mut spec = business_engine::parse(source)?;
        for path in [
            "/reports/0/source",
            "/reports/0/filter/field",
            "/reports/0/group_by",
        ] {
            let mut invalid = spec.clone();
            *invalid.pointer_mut(path).unwrap() = json!("unknown.list");
            assert!(business_engine::validate(&invalid).is_err());
            *invalid.pointer_mut(path).unwrap() = json!("bad; DROP TABLE customers");
            assert!(business_engine::validate(&invalid).is_err());
        }
        spec["roles"]["report_only"] = json!({
            "scope": "tenant",
            "allow": [spec["reports"][0]["permission"]]
        });
        business_engine::validate(&spec)?;
        check_generated(&spec, include_str!("report_checks.rs"))?;
    }
    let inventory = business_engine::parse(include_str!("../../examples/inventory.json"))?;
    for (path, value, expected) in [
        (
            "/reports/0/filter/lte_field",
            "missing",
            "/reports/0/filter/lte_field",
        ),
        (
            "/reports/0/filter/lte_field",
            "low_stock_threshold; DROP TABLE products",
            "/reports/0/filter/lte_field",
        ),
        (
            "/reports/0/filter/lte_field",
            "name",
            "/reports/0/filter/lte_field",
        ),
        ("/reports/0/group_by", "stock", "/reports/0/group_by"),
    ] {
        let mut invalid = inventory.clone();
        *invalid.pointer_mut(path).unwrap() = json!(value);
        let error = business_engine::validate(&invalid).unwrap_err();
        assert!(
            error.starts_with(expected),
            "expected error at {expected}, got {error}"
        );
    }
    let mut extra = inventory;
    extra["reports"][0]["sql"] = json!("SELECT * FROM products");
    let error = business_engine::validate(&extra).unwrap_err();
    assert!(
        error.starts_with("/reports/0"),
        "expected error at /reports/0, got {error}"
    );
    Ok(())
}

fn check_generated(spec: &Value, checks: &str) -> Result<()> {
    let dir = build_fixture(spec, checks)?;
    assert!(
        Command::new("cargo")
            .args(["test", "--locked", "--lib"])
            .current_dir(dir.path())
            .status()?
            .success()
    );
    Ok(())
}

fn build_fixture(spec: &Value, checks: &str) -> Result<tempfile::TempDir> {
    let mut files = render(spec)?;
    migrations::generate(spec, &Files::new(), &mut files)?;
    files.get_mut("src/checks.rs").unwrap().push_str(checks);
    let dir = tempfile::tempdir()?;
    for (name, data) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, data)?;
    }
    Ok(dir)
}

#[test]
#[ignore = "requires Node, npm and Playwright Chromium installed by the browser CI step"]
fn generated_report_browser() -> Result<()> {
    for source in [
        include_str!("../../examples/crm.json"),
        include_str!("../../examples/inventory.json"),
    ] {
        let spec = business_engine::parse(source)?;
        let dir = build_fixture(&spec, "")?;
        assert!(
            Command::new("node")
                .arg("templates/web/reports.mjs")
                .arg(dir.path())
                .status()?
                .success()
        );
    }
    Ok(())
}
