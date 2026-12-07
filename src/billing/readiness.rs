//! Payment readiness — the ONE read that answers "can a buyer pay on this install right now?"
//! (rebuilt for per-plan processors, kanban t_d1a19cf8).
//!
//! Why it changed. Until now the answer came from opening each plan's PASTED hosted page over HTTPS: a
//! page that answered 2xx counted as a live till. That whole concept is retired — migration 241 dropped
//! `plans.checkout_url` because a pasted page took no money inside the product, heard no provider
//! confirmation, and left every plan with two doors. The live question is now the one the till actually
//! asks at purchase time:
//!
//!   * which processor does this plan charge on (its own, else the platform's active one);
//!   * has that processor's Test connection PASSED on the platform's own workspace;
//!   * is that processor's key actually stored and enabled?
//!
//! `can_sell` answers for the BUYER, not for the till: true when every active paid plan can be paid
//! through one of the two doors — a proved card processor, or the operator's own published "how to
//! pay" instructions. `card_checkout` keeps the narrower card-only fact, `payment_path` names the open
//! door, and `plans[]` still carries each plan's processor verdict. Nothing here makes an outbound
//! request, so a slow payment host can never be reported as a shut till, and the read is cheap enough
//! to answer on every dashboard open.
//!
//! Route: `GET /api/billing/readiness` (platform-admin only, because it is a statement about the
//! platform's own catalogue). `?fresh=1` is still accepted by callers and no longer matters.

use crate::auth::models::Claims;
use crate::auth::platform_admin::require_platform_admin;
use crate::errors::ApiResult;
use crate::payment_processors::slots;
use crate::AppState;
use axum::{
    extract::{Extension, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Default, Deserialize)]
pub struct ReadinessQuery {
    #[serde(default)]
    pub fresh: Option<String>,
}

/// One paid plan's verdict, from the same facts the till reads.
fn verdict(
    plan_processor: Option<&str>,
    platform_active: Option<&str>,
    tested: &[String],
    configured: &[String],
) -> (&'static str, Option<String>) {
    let provider = plan_processor
        .map(str::to_string)
        .or_else(|| platform_active.map(str::to_string));
    let Some(provider) = provider.filter(|p| slots::is_known(p)) else {
        return (
            "no_processor",
            Some(
                "this plan names no payment processor and the platform has no active one"
                    .to_string(),
            ),
        );
    };
    if !tested.contains(&provider) {
        return (
            "processor_untested",
            Some(format!(
                "{} has not passed its Test connection yet",
                slots::provider_name(&provider)
            )),
        );
    }
    if !configured.contains(&provider) {
        return (
            "not_configured",
            Some(format!(
                "{} has no enabled key stored on this install",
                slots::provider_name(&provider)
            )),
        );
    }
    ("ok", Some(provider))
}

pub async fn payment_readiness(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(_q): Query<ReadinessQuery>,
) -> ApiResult<Json<Value>> {
    require_platform_admin(&s.db, &c.sub).await?;

    // A plan is "paid" when either interval costs something.
    let paid: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT slug, payment_processor FROM plans \
          WHERE is_active = true AND (price_monthly::float8 > 0 OR price_yearly::float8 > 0) \
          ORDER BY sort_order ASC NULLS LAST, price_monthly ASC NULLS LAST, name ASC",
    )
    .fetch_all(&s.db)
    .await?;

    let platform = slots::platform_tenant(&s.db).await;
    let platform_active = match platform {
        Some(t) => slots::active_for(&s.db, t).await.map(|(p, _)| p),
        None => None,
    };
    let (tested, configured) = match platform {
        Some(t) => {
            let tested = slots::tested_processors(&s.db, t).await;
            let mut configured = Vec::new();
            for provider in slots::PROVIDERS {
                if slots::load(&s.db, t, provider)
                    .await
                    .ok()
                    .flatten()
                    .map(|slot| slot.configured())
                    .unwrap_or(false)
                {
                    configured.push(provider.to_string());
                }
            }
            (tested, configured)
        }
        None => (Vec::new(), Vec::new()),
    };

    let mut plans: Vec<Value> = Vec::with_capacity(paid.len());
    let mut unpayable: Vec<String> = Vec::new();
    let mut ok_count = 0usize;
    for (slug, plan_processor) in &paid {
        let (reason, detail) = verdict(
            plan_processor.as_deref(),
            platform_active.as_deref(),
            &tested,
            &configured,
        );
        if reason != "ok" {
            unpayable.push(slug.clone());
        } else {
            ok_count += 1;
        }
        plans.push(json!({
            "slug": slug,
            "processor": detail,
            "reason": reason,
            "has_processor": plan_processor.is_some(),
            // Kept so an older caller reading the link era does not print a wrong claim.
            "has_link": false,
            "link_ok": Value::Null,
        }));
    }

    // THE OTHER MONEY DOOR (2026-11-30). A card till is not the only way a visitor can be told to
    // pay: the public price list carries the operator's own "how to pay" words (admin_settings key
    // `billing`, `payment_instructions`), and the page HIDES that block when they are empty. Two
    // different gaps then look identical from the console — "no processor" and "nobody is told how
    // to pay" — so both are answered in one read. Measured on this install before the change: every
    // paid plan was `no_processor` AND the instructions were empty, i.e. a visitor had no stated
    // path to pay at all while the card only ever named the processor.
    let how_to_pay = crate::billing_instructions::load(&s.db).await;
    let how_to_pay_written = how_to_pay
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    // ONE ANSWER FOR BOTH DOORS (2026-12-06). `can_sell` used to read the card arm alone, so an
    // install that takes payment by hand from instructions it published still reported "cannot
    // sell" — the console already refused to shout it (dashboard.js reads `visitor_can_pay`), but
    // this field and the plan list below kept contradicting it. A buyer who is told where to send
    // the money CAN pay, so that is what `can_sell` answers; `card_checkout` keeps the narrower
    // "a card till is wired" fact, and `payment_path` names which door is open.
    let card_all_ok = !paid.is_empty() && ok_count == paid.len();
    let visitor_can_pay = card_all_ok || how_to_pay_written;
    let payment_path = if card_all_ok {
        "card"
    } else if how_to_pay_written {
        "instructions"
    } else {
        "none"
    };
    // Per-plan processor truth stays in `plans[]`; this list names the plans a visitor cannot pay
    // for AT ALL — empty once the operator has published a way to send the money.
    let unpayable_now: Vec<String> = if visitor_can_pay {
        Vec::new()
    } else {
        unpayable.clone()
    };

    Ok(Json(json!({
        "can_sell": visitor_can_pay,
        // "the card till is wired at all" — one working processor beside the plans that use it.
        "card_checkout": ok_count > 0,
        "all_plans_have_card": card_all_ok,
        // Can a VISITOR on the public price list be told how to send the money, by either door?
        "how_to_pay": {
            "written": how_to_pay_written,
            // The pricing page renders the block only when the words exist; same fact, named for a reader.
            "shown_on_pricing_page": how_to_pay_written,
        },
        "visitor_can_pay": visitor_can_pay,
        "payment_path": payment_path,
        "paid_plans": paid.len(),
        "plans_ok": ok_count,
        "unpayable_plans": unpayable_now,
        "plans_without_card_processor": unpayable,
        "plans": plans,
        "platform_active_processor": platform_active,
        "tested_processors": tested,
        "configured_processors": configured,
        "checked_at": chrono::Utc::now().to_rfc3339(),
    })))
}

#[cfg(test)]
mod tests {
    use super::verdict;

    #[test]
    fn a_plan_is_sellable_only_on_a_proved_processor() {
        let tested = vec!["nmi".to_string()];
        let configured = vec!["nmi".to_string()];
        assert_eq!(verdict(Some("nmi"), None, &tested, &configured).0, "ok");
        // Named, tested, but no key stored.
        assert_eq!(
            verdict(Some("nmi"), None, &tested, &Vec::new()).0,
            "not_configured"
        );
        // Named but never proved.
        assert_eq!(
            verdict(Some("epi"), None, &tested, &configured).0,
            "processor_untested"
        );
        // Nothing named anywhere.
        assert_eq!(verdict(None, None, &tested, &configured).0, "no_processor");
        // A plan with no processor inherits the platform's active one.
        assert_eq!(verdict(None, Some("nmi"), &tested, &configured).0, "ok");
    }
}
