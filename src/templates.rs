use super::{Result, parse};
use serde_json::{Value, json};

pub struct Template {
    pub id: &'static str,
    pub name_zh: &'static str,
    pub name_en: &'static str,
    pub summary_zh: &'static str,
    pub summary_en: &'static str,
    pub raw: &'static str,
}

pub const TEMPLATES: &[Template] = &[
    Template {
        id: "payment-demo",
        name_zh: "金流管理展示",
        name_en: "Payment Demo",
        summary_zh: "訂單管理、模擬付款、部分退款、每日營收報表與角色權限展示（僅模擬交易，不含真實金流）。",
        summary_en: "Orders, mock payments, partial refunds, daily revenue report, and role permissions (mock only, no live payments).",
        raw: include_str!("../examples/payment-demo.json"),
    },
    Template {
        id: "inventory-app",
        name_zh: "商品與庫存管理",
        name_en: "Inventory Management",
        summary_zh: "管理商品唯一 SKU、入出庫異動明細、現存量與低庫存提醒，支援並行扣庫防超賣。",
        summary_en: "Manage unique SKU products, stock movement ledger, balances, low-stock alerts, and oversell prevention.",
        raw: include_str!("../examples/inventory.json"),
    },
    Template {
        id: "crm-app",
        name_zh: "客戶管理 CRM",
        name_en: "CRM & Follow-ups",
        summary_zh: "管理客戶資料、負責人範圍隔離、聯絡遮罩與跟進紀錄／到期提醒（無金流依賴）。",
        summary_en: "Manage customers, owner scoping, contact masking, and follow-up due tracking (no payment dependency).",
        raw: include_str!("../examples/crm.json"),
    },
    Template {
        id: "erp-app",
        name_zh: "進銷存 ERP",
        name_en: "ERP Procurement & Sales",
        summary_zh: "串接供應商、採購單、銷售單與庫存異動，支援草稿隔離、原子收出貨、沖銷追溯與回滾（不含總帳與真實金流）。",
        summary_en: "Connect suppliers, purchase/sales orders, and stock ledger with draft isolation, atomic posting, reversal, and rollback.",
        raw: include_str!("../examples/erp.json"),
    },
    Template {
        id: "hr-app",
        name_zh: "人事與員工名冊",
        name_en: "HR & Employee Directory",
        summary_zh: "管理部門、唯一員工編號、職務與到離職歷程，落實角色欄位權限與跨部門隔離（不含薪資計算）。",
        summary_en: "Manage departments, unique employee codes, roles, and active/terminated history with scoped access (no payroll).",
        raw: include_str!("../examples/hr.json"),
    },
    Template {
        id: "booking-app",
        name_zh: "預約管理",
        name_en: "Booking & Conflict Check",
        summary_zh: "管理資源、服務長度與台北時間預約日程，提供重疊衝突防護、相鄰時段可用、改期回滾與並行搶單保護。",
        summary_en: "Manage resources, durations, and Asia/Taipei bookings with overlap checks, adjacent slots, safe reschedules, and concurrency guard.",
        raw: include_str!("../examples/booking.json"),
    },
];

pub fn find(id: &str) -> Result<(&'static Template, Value)> {
    let tpl = TEMPLATES
        .iter()
        .find(|t| t.id == id)
        .ok_or("unknown template")?;
    let spec = parse(tpl.raw)?;
    Ok((tpl, spec))
}

pub fn catalog() -> Result<Vec<Value>> {
    let mut list = Vec::new();
    for tpl in TEMPLATES {
        let spec = parse(tpl.raw)?;
        let entities: Vec<Value> = spec["entities"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| json!({"id": e["id"], "fields": e["fields"]}))
            .collect();
        let roles: Vec<Value> = spec["roles"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| json!({"id": k, "scope": v["scope"], "allow": v["allow"]}))
            .collect();
        let has_payments = spec["payments"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty());
        list.push(json!({
            "id": tpl.id,
            "name_zh": tpl.name_zh,
            "name_en": tpl.name_en,
            "summary_zh": tpl.summary_zh,
            "summary_en": tpl.summary_en,
            "spec_version": spec["spec_version"],
            "mode": spec["mode"],
            "currency": spec["currency"],
            "timezone": spec["timezone"],
            "mock_only": has_payments,
            "entities": entities,
            "roles": roles,
            "reports": spec["reports"],
            "payments": spec["payments"],
            "page_title": spec.pointer("/pages/0/title").unwrap_or(&Value::Null),
        }));
    }
    Ok(list)
}
