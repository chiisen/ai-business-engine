use super::{
    api::{App, Filter, Identity, SPEC, create_record, delete_record, list_records, update_record},
    open,
};
use axum::http::StatusCode;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex};

const TENANT_A: &str = "00000000-0000-0000-0000-000000000001";
const TENANT_B: &str = "00000000-0000-0000-0000-000000000002";
const USER_A: &str = "00000000-0000-0000-0000-000000000011";
const USER_B: &str = "00000000-0000-0000-0000-000000000012";

fn sample_value(ty: &str, suffix: u32) -> Value {
    match ty {
        "uuid" => json!(format!("00000000-0000-0000-0000-{suffix:012}")),
        "string" => json!(format!("val-{suffix}")),
        "money" | "integer" => json!(100 + i64::from(suffix)),
        "boolean" => json!(true),
        "datetime" => json!("2026-12-26T00:00:00Z"),
        "order_status" => json!("pending"),
        _ => json!(format!("val-{suffix}")),
    }
}

fn app_for(db: Arc<Mutex<rusqlite::Connection>>, role: &str, tenant: &str, user: &str) -> App {
    App {
        db,
        identity: Some(Identity {
            role: role.into(),
            tenant: tenant.into(),
            user: user.into(),
        }),
    }
}

#[test]
fn entity_crud_and_permissions() {
    let conn = open(":memory:").unwrap();
    conn.execute("INSERT INTO tenants VALUES(?1)", [TENANT_A])
        .unwrap();
    conn.execute("INSERT INTO tenants VALUES(?1)", [TENANT_B])
        .unwrap();
    let db = Arc::new(Mutex::new(conn));
    let entities = SPEC["entities"].as_array().unwrap();
    let roles = SPEC["roles"].as_object().unwrap();

    // Find a role with create/list/update/delete for the first entity without FK refs, or fallback to first.
    let target = entities
        .iter()
        .find(|e| e.get("references").is_none())
        .unwrap_or(&entities[0]);
    let name = target["id"].as_str().unwrap();
    let role_full = roles
        .iter()
        .find(|(_, r)| {
            let allow = r["allow"].as_array().unwrap();
            ["list", "create", "update", "delete"]
                .iter()
                .all(|op| allow.iter().any(|v| v == &format!("{name}.{op}")))
        })
        .map(|(k, _)| k.as_str());

    if let Some(role) = role_full {
        let app = app_for(db.clone(), role, TENANT_A, USER_A);
        let mut obj = Map::new();
        let rec_id = "00000000-0000-0000-0000-000000000101";
        obj.insert("id".into(), json!(rec_id));
        for (k, ty) in target["fields"].as_object().unwrap() {
            if !matches!(k.as_str(), "id" | "tenant_id" | "owner_id") {
                obj.insert(k.clone(), sample_value(ty.as_str().unwrap(), 1));
            }
        }
        if let Some(field) = target["state"]["field"].as_str() {
            obj.remove(field);
        }
        create_record(&app, name, Value::Object(obj.clone())).unwrap();
        let listed = list_records(&app, name, Filter::default()).unwrap().0;
        assert_eq!(listed["total"], 1);

        // Tenant isolation: Tenant B cannot see or delete Tenant A's record.
        let other = app_for(db.clone(), role, TENANT_B, USER_B);
        assert_eq!(
            list_records(&other, name, Filter::default()).unwrap().0["total"],
            0
        );
        assert_eq!(
            delete_record(&other, name, rec_id).unwrap_err().0,
            StatusCode::NOT_FOUND
        );

        // Unique constraint returns 409 Conflict if any unique field is declared.
        if target
            .get("unique")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            let mut dup = obj.clone();
            dup.insert("id".into(), json!("00000000-0000-0000-0000-000000000102"));
            assert_eq!(
                create_record(&app, name, Value::Object(dup)).unwrap_err().0,
                StatusCode::CONFLICT
            );
        }

        // Update & delete succeed for authorized owner/tenant.
        if let Some((k, ty)) = target["fields"].as_object().unwrap().iter().find(|(k, _)| {
            !matches!(k.as_str(), "id" | "tenant_id" | "owner_id")
                && target["state"]["field"] != k.as_str()
        }) {
            let mut patch = Map::new();
            patch.insert(k.clone(), sample_value(ty.as_str().unwrap(), 2));
            update_record(&app, name, rec_id, Value::Object(patch)).unwrap();
        }
        delete_record(&app, name, rec_id).unwrap();
        assert_eq!(
            list_records(&app, name, Filter::default()).unwrap().0["total"],
            0
        );
    }

    // Verify unauthorized role is rejected with 403.
    let unauth = app_for(db.clone(), "nonexistent", TENANT_A, USER_A);
    assert_eq!(
        list_records(&unauth, name, Filter::default())
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        create_record(&unauth, name, json!({})).unwrap_err().0,
        StatusCode::FORBIDDEN
    );

    // Verify foreign key reference rejection (400) if any entity declares references.
    if let Some(child) = entities.iter().find(|e| e.get("references").is_some()) {
        let child_name = child["id"].as_str().unwrap();
        let child_role = roles
            .iter()
            .find(|(_, r)| {
                r["allow"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v == &format!("{child_name}.create"))
            })
            .map(|(k, _)| k.as_str());
        if let Some(role) = child_role {
            let app = app_for(db, role, TENANT_A, USER_A);
            let mut obj = Map::new();
            obj.insert("id".into(), json!("00000000-0000-0000-0000-000000000201"));
            for (k, ty) in child["fields"].as_object().unwrap() {
                if !matches!(k.as_str(), "id" | "tenant_id" | "owner_id") {
                    obj.insert(k.clone(), sample_value(ty.as_str().unwrap(), 999));
                }
            }
            if let Some(field) = child["state"]["field"].as_str() {
                obj.remove(field);
            }
            assert_eq!(
                create_record(&app, child_name, Value::Object(obj))
                    .unwrap_err()
                    .0,
                StatusCode::BAD_REQUEST
            );
        }
    }
}
