use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Plan {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub price_monthly: Decimal,
    pub price_yearly: Decimal,
    pub features: serde_json::Value,
    /// The processor that charges for THIS plan — a real reference to `available_providers.key`
    /// (`stripe` | `nmi` | `epi`), never free text. NULL = inherit the platform's active processor
    /// (kanban t_d1a19cf8). A plan has no pasted hosted page any more; migration 241 retired it and
    /// preserved any value in `legacy_payment_note`.
    pub payment_processor: Option<String>,
    pub legacy_payment_note: Option<String>,
    pub thank_you_url: Option<String>,
    pub is_active: bool,
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// one_time | recurring. Recurring requires an interval — refused at the door otherwise.
    #[serde(default)]
    pub price_type: Option<String>,
    #[serde(default)]
    pub billing_interval: Option<String>,
    #[serde(default)]
    pub billing_interval_count: Option<i32>,
}

/// Creating a plan.
///
/// `deny_unknown_fields` is deliberate (2026-11-25): the struct used to accept any key and silently drop
/// what it did not know, so nine different spellings of a billing interval each returned 200 while saving
/// nothing. A 200 that stores nothing is worse than a refusal — it looks like it worked. Now a key this
/// endpoint does not take is a 400 that names the key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePlanRequest {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub price_monthly: f64,
    pub price_yearly: f64,
    pub features: serde_json::Value,
    /// The processor that charges for THIS plan — a real reference to `available_providers.key`
    /// (`stripe` | `nmi` | `epi`), never free text. NULL = inherit the platform's active processor
    /// (kanban t_d1a19cf8). A plan has no pasted hosted page any more; migration 241 retired it and
    /// preserved any value in `legacy_payment_note`.
    pub payment_processor: Option<String>,
    pub legacy_payment_note: Option<String>,
    pub thank_you_url: Option<String>,
    /// "one_time" or "recurring".
    #[serde(default, alias = "priceType")]
    pub price_type: Option<String>,
    /// day / week / month / year.
    #[serde(
        default,
        alias = "interval",
        alias = "billingInterval",
        alias = "billingPeriod"
    )]
    pub billing_interval: Option<String>,
    /// e.g. 3 with billing_interval="month" is quarterly.
    #[serde(default, alias = "intervalCount", alias = "billingIntervalCount")]
    pub billing_interval_count: Option<i32>,
    /// Draft a tier OFF SALE (2026-12-10). A plan used to be created ON SALE, so a tier saved from
    /// the console was already being offered to visitors on the public price list before anyone
    /// had reviewed it. Omitted = on sale, i.e. the previous behaviour.
    #[serde(default)]
    pub is_active: Option<bool>,
    /// The operator's PIN on the price list (cheapest-first is the tie-break). Neither write arm
    /// accepted it, so a plan could only be ordered by SQL (kanban t_85e3eab3's successor).
    #[serde(default)]
    pub sort_order: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatePlanRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub price_monthly: Option<f64>,
    pub price_yearly: Option<f64>,
    pub features: Option<serde_json::Value>,
    /// Absent = leave the plan's processor alone; `""` = clear it (inherit the platform's); a name =
    /// switch it, refused unless that processor's Test connection has PASSED.
    #[serde(default)]
    pub payment_processor: Option<String>,
    pub thank_you_url: Option<String>,
    pub is_active: Option<bool>,
    /// "one_time" or "recurring".
    #[serde(default, alias = "priceType")]
    pub price_type: Option<String>,
    /// day / week / month / year.
    #[serde(
        default,
        alias = "interval",
        alias = "billingInterval",
        alias = "billingPeriod"
    )]
    pub billing_interval: Option<String>,
    #[serde(default, alias = "intervalCount", alias = "billingIntervalCount")]
    pub billing_interval_count: Option<i32>,
    /// The operator's PIN on the price list. Absent = leave it alone.
    #[serde(default)]
    pub sort_order: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TenantPlan {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub plan_id: Uuid,
    pub status: String,
    pub billing_cycle: String,
    pub trial_ends_at: Option<DateTime<Utc>>,
    pub current_period_starts_at: DateTime<Utc>,
    pub current_period_ends_at: DateTime<Utc>,
    pub feature_overrides: serde_json::Value,
    pub canceled_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSubscriptionRequest {
    pub plan_id: Uuid,
    pub billing_cycle: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSubscriptionRequest {
    pub plan_id: Option<Uuid>,
    pub billing_cycle: Option<String>,
    pub feature_overrides: Option<serde_json::Value>,
}

/// Body of `PUT /api/admin/tenants/:id/plan` — the operator's plan-assignment instrument
/// (kanban t_f1ffb865).
///
/// The tenant is the PATH parameter, never a claim: that is the whole point of the route — the
/// two `/api/billing/subscription` writers take the tenant from `Claims.aid`, so the platform
/// could only ever write its OWN workspace and no caller could move ANOTHER tenant onto a plan.
///
/// `plan_slug` is the preferred handle (it is unique in `plans`, and it is what the admin
/// console's own plan list carries); `plan_id` is accepted too so a caller already holding the
/// uuid does not have to look the slug up. At least one of them is required.
///
/// `billing_cycle` is genuinely optional: omitted, an existing row KEEPS its cycle and a tenant
/// with no row yet gets `BILLING_CYCLES[0]` (monthly). The schema's CHECK constraint is the only
/// vocabulary (`monthly` | `yearly`) and it is enforced on both paths.
#[derive(Debug, Deserialize)]
pub struct AssignPlanRequest {
    #[serde(default)]
    pub plan_slug: Option<String>,
    #[serde(default)]
    pub plan_id: Option<Uuid>,
    #[serde(default)]
    pub billing_cycle: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct FeaturesResponse {
    pub plan: PlanSummary,
    pub features: serde_json::Value,
    pub limits: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct PlanSummary {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub payment_processor: Option<String>,
    pub thank_you_url: Option<String>,
}

/// Merge overrides into plan features, override wins
pub fn merge_features(
    plan_features: &serde_json::Value,
    overrides: &serde_json::Value,
) -> (serde_json::Value, serde_json::Value) {
    use serde_json::{Map, Value};
    let mut features = Map::new();
    let mut limits = Map::new();

    if let Some(pf) = plan_features.as_object() {
        for (k, v) in pf {
            let val = overrides.get(k).unwrap_or(v);
            if v.is_number() {
                limits.insert(k.clone(), val.clone());
            } else {
                features.insert(k.clone(), val.clone());
            }
        }
    }
    // Add any override-only keys
    if let Some(ov) = overrides.as_object() {
        for (k, v) in ov {
            if !plan_features
                .as_object()
                .is_some_and(|pf| pf.contains_key(k))
            {
                if v.is_number() {
                    limits.insert(k.clone(), v.clone());
                } else {
                    features.insert(k.clone(), v.clone());
                }
            }
        }
    }

    (Value::Object(features), Value::Object(limits))
}
