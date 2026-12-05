//! Recurring revenue — what this install actually bills each month.
//!
//! `GET /api/billing/revenue` (platform-admin only, exactly like `readiness`): the operator's own
//! answer to "what is this business worth per month?". Until this route existed nothing in either
//! console showed a recurring figure — the tenant dashboard carries the workspace's own pipeline,
//! and the operator had to add up `tenant_plans` by hand.
//!
//! The arithmetic is deliberately one-sided and named:
//!   * a subscription bills its plan's OWN price — `price_monthly` on a monthly cycle, `price_yearly`
//!     divided by twelve on a yearly one (a yearly plan is not twelve monthly charges);
//!   * only `status = 'active'` counts toward MRR. A `trialing` seat bills nothing yet and a
//!     `past_due` seat is money owed, not money taken, so both are reported separately and named;
//!   * the operator's OWN workspaces never inflate it: the platform workspace (`swiftsoftware`),
//!     every `tenants.is_portfolio` row (SwiftImpact, ZaarHub, Giraudy, the city sites) and every
//!     probe/test row (`probe_harness` stamp or a `probe-`/`verify-`/`test-` slug) are counted in
//!     their own buckets, with the seat value they would have billed stated separately.
//!
//! That last rule is what makes the number honest: a portfolio workspace seated on Agency is not a
//! customer paying $149, and reporting it as one is how an install believes it has revenue it does
//! not have.

use crate::auth::models::Claims;
use crate::auth::platform_admin::require_platform_admin;
use crate::errors::ApiResult;
use crate::AppState;
use axum::{
    extract::{Extension, State},
    Json,
};
use serde_json::{json, Value};
use sqlx::Row;
use std::collections::BTreeMap;

/// The platform's own workspace — the install selling itself is not a customer.
pub const PLATFORM_TENANT_SLUG: &str = "swiftsoftware";

/// What one month of this plan costs, in cents, at the cycle the subscription actually bills on.
///
/// `year`/`yearly`/`annual` divide the annual price by twelve; anything else reads the monthly
/// price. A non-positive or non-finite price bills nothing (the Free tier, and a plan row whose
/// price was never set), so a broken row can never produce NaN in an MRR figure.
pub fn monthly_cents(price_monthly: f64, price_yearly: f64, billing_cycle: &str) -> i64 {
    let cycle = billing_cycle.trim().to_ascii_lowercase();
    let yearly = matches!(cycle.as_str(), "year" | "yearly" | "annual" | "annually");
    let price = if yearly {
        price_yearly / 12.0
    } else {
        price_monthly
    };
    if !price.is_finite() || price <= 0.0 {
        return 0;
    }
    (price * 100.0).round() as i64
}

/// Is this row a test/probe workspace that must never be counted as a customer?
fn is_test_workspace(slug: &str, probe_harness: &str) -> bool {
    if !probe_harness.trim().is_empty() {
        return true;
    }
    let s = slug.trim().to_ascii_lowercase();
    s.starts_with("probe-") || s.starts_with("verify-") || s.starts_with("test-")
}

pub async fn revenue_summary(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    require_platform_admin(&s.db, &c.sub).await?;

    let rows = sqlx::query(
        "SELECT t.slug, t.name, COALESCE(t.is_portfolio, false) AS is_portfolio, \
                COALESCE(t.probe_harness, '') AS probe_harness, \
                p.slug AS plan_slug, p.name AS plan_name, \
                tp.status, COALESCE(tp.billing_cycle, 'monthly') AS billing_cycle, \
                COALESCE(p.price_monthly, 0)::float8 AS price_monthly, \
                COALESCE(p.price_yearly, 0)::float8 AS price_yearly, \
                tp.current_period_ends_at \
           FROM tenant_plans tp \
           JOIN tenants t ON t.id = tp.tenant_id \
           JOIN plans p ON p.id = tp.plan_id \
          WHERE tp.status IN ('active', 'trialing', 'past_due') \
          ORDER BY t.slug",
    )
    .fetch_all(&s.db)
    .await?;

    let mut mrr_cents: i64 = 0;
    let mut paying: i64 = 0;
    let mut customers_total: i64 = 0;
    let mut customers_on_free: i64 = 0;
    let mut trials: i64 = 0;
    let mut own_workspaces: i64 = 0;
    let mut own_seats_cents: i64 = 0;
    let mut test_workspaces: i64 = 0;
    // slug -> (name, workspaces, mrr cents)
    let mut by_plan: BTreeMap<String, (String, i64, i64)> = BTreeMap::new();
    let mut at_risk: Vec<Value> = Vec::new();

    for row in rows {
        let slug: String = row.get("slug");
        let name: String = row.get("name");
        let is_portfolio: bool = row.get("is_portfolio");
        // `tenants.probe_harness` is NULLABLE and holds NULLs today; the COALESCE makes the selected
        // column non-null, and decoding it as an Option keeps a future NULL row from panicking a
        // process built with panic=abort (the deploy gate's rowget rule).
        let probe_harness: String = row
            .try_get::<Option<String>, _>("probe_harness")?
            .unwrap_or_default();
        let plan_slug: String = row.get("plan_slug");
        let plan_name: String = row.get("plan_name");
        let status: String = row.get("status");
        let cycle: String = row.get("billing_cycle");
        let price_monthly: f64 = row.get("price_monthly");
        let price_yearly: f64 = row.get("price_yearly");
        let period_end: Option<chrono::DateTime<chrono::Utc>> = row.get("current_period_ends_at");

        let cents = monthly_cents(price_monthly, price_yearly, &cycle);

        if is_test_workspace(&slug, &probe_harness) {
            test_workspaces += 1;
            continue;
        }
        if is_portfolio || slug == PLATFORM_TENANT_SLUG {
            own_workspaces += 1;
            own_seats_cents += cents;
            continue;
        }

        customers_total += 1;
        if cents <= 0 {
            customers_on_free += 1;
            continue;
        }
        if status == "trialing" {
            trials += 1;
        }
        if status == "past_due" {
            at_risk.push(json!({
                "workspace": slug,
                "name": name,
                "plan": plan_name,
                "monthly_cents": cents,
                "period_ends_at": period_end,
            }));
            continue; // owed, not taken — never inside MRR
        }
        // status == "active" and the plan costs something
        paying += 1;
        mrr_cents += cents;
        let entry = by_plan
            .entry(plan_slug)
            .or_insert_with(|| (plan_name.clone(), 0, 0));
        entry.1 += 1;
        entry.2 += cents;
    }

    let by_plan_json: Vec<Value> = by_plan
        .into_iter()
        .map(|(slug, (name, workspaces, cents))| {
            json!({
                "slug": slug,
                "name": name,
                "workspaces": workspaces,
                "mrr_cents": cents,
                "share_pct": if mrr_cents > 0 {
                    (cents as f64 * 1000.0 / mrr_cents as f64).round() / 10.0
                } else {
                    0.0
                },
            })
        })
        .collect();

    Ok(Json(json!({
        "as_of": chrono::Utc::now(),
        "currency": "USD",
        "mrr_cents": mrr_cents,
        "arr_cents": mrr_cents.saturating_mul(12),
        "paying_customers": paying,
        "customers_total": customers_total,
        "customers_on_free": customers_on_free,
        "trials": trials,
        "own_workspaces": own_workspaces,
        "own_seats_cents": own_seats_cents,
        "test_workspaces": test_workspaces,
        "by_plan": by_plan_json,
        "at_risk": at_risk,
        "note": "Monthly recurring revenue from real customer workspaces only: each active \
                 subscription bills its plan's own price (monthly as priced, yearly divided by \
                 twelve). Your own and portfolio workspaces, the platform workspace and probe rows \
                 are counted in their own buckets and never inside MRR. Past-due seats are owed \
                 money, not taken money, so they are listed separately; a trial bills nothing yet.",
    })))
}

#[cfg(test)]
mod tests {
    use super::monthly_cents;

    #[test]
    fn monthly_price_bills_its_own_amount() {
        assert_eq!(monthly_cents(149.0, 1490.0, "monthly"), 14_900);
    }

    #[test]
    fn a_yearly_price_is_a_twelfth_per_month_not_the_monthly_price() {
        // 1490/12 = 124.1666… -> 12417 cents, NOT 14900 (the monthly price on the same row).
        assert_eq!(monthly_cents(149.0, 1490.0, "yearly"), 12_417);
        assert_eq!(monthly_cents(149.0, 1490.0, "annual"), 12_417);
    }

    #[test]
    fn a_free_plan_bills_nothing_and_never_produces_a_nan() {
        assert_eq!(monthly_cents(0.0, 0.0, "monthly"), 0);
        assert_eq!(monthly_cents(f64::NAN, 10.0, "monthly"), 0);
        assert_eq!(monthly_cents(-5.0, 0.0, "monthly"), 0);
    }
}
