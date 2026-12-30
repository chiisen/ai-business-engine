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
    let mut files = render(&spec)?;
    migrations::generate(&spec, &Files::new(), &mut files)?;
    files
        .get_mut("src/checks.rs")
        .unwrap()
        .push_str(include_str!("state_checks.rs"));
    let dir = tempfile::tempdir()?;
    for (name, data) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, data)?;
    }
    assert!(
        Command::new("cargo")
            .args(["test", "--locked", "--lib"])
            .current_dir(dir.path())
            .status()?
            .success()
    );
    Ok(())
}
