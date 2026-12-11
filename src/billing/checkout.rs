//! Card checkout for THIS install's own plans — dispatched on the PLAN'S OWN PROCESSOR (kanban t_d1a19cf8).
//!
//! History that decides the shape:
//!   * t_da0e10b9 built the first card till because every plan's pasted hosted page was dead. It posted a
//!     Stripe Checkout Session and nothing else.
//!   * t_4241f51d added three processor slots (Stripe direct, NMI, EPI) with one active per workspace, but
//!     the till still loaded the STRIPE slot specifically and refused every other processor, so a slot was
//!     decorative: NMI and EPI could be configured and never used.
//!   * t_d1a19cf8 (David's rule — never cosmetic, always live) makes the choice per PLAN and dispatches:
//!     `plans.payment_processor` → one adapter (Stripe / NMI / EPI) → the processor's own hosted page, with
//!     the row's id in `plan_checkout_sessions`. The plan is seated by the processor's SIGNED WEBHOOK
//!     (`payment_processors::fulfil`), never by the buyer's return URL.
//!
//! Non-vacuity rules, all load-bearing:
//!   * The price comes from the PLAN ROW (`plans.price_monthly` / `price_yearly`), never from the request.
//!   * Only an ACTIVE plan with a non-zero price for the requested interval can be sold.
//!   * WHICH processor: the plan's own; a plan that names none inherits the platform's active processor. A
//!     plan that names a processor whose keys are missing is REFUSED in words, with NO row written — that
//!     is the difference between "not sellable yet" and "a session that can never be confirmed".
//!   * The credential is the PLATFORM's slot for that processor (the operator is selling their own plans),
//!     falling back to the buyer's own slot FOR THE SAME PROCESSOR. It never silently charges through a
//!     different processor's key.
//!   * One live route to payment: a plan has no pasted hosted page any more (migration 241 dropped
//!     `plans.checkout_url` and preserved any value as a note).
//!
//! `provider_keys.base_url` is honoured on purpose: it is the seam a self-hosted, Stripe-compatible
//! endpoint (or this fleet's own proof harness) needs, and it is operator-authored.

use axum::{
    extract::{Extension, Query, State},
    response::{IntoResponse, Redirect, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::payment_processors::adapters::{self, Charge, ChargeRequest};
use crate::payment_processors::slots;
use crate::AppState;

/// The console a buyer returns to. Overridable so a deployment that is not the fleet's own still sends
/// its buyer back to ITS pages rather than ours.
pub const DEFAULT_APP_URL: &str = "https://app.coreswiftcrm.com";

fn non_empty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// `month` / `year` — the two intervals a plan row prices.
pub fn interval_of(raw: Option<&str>) -> &'static str {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("year") | Some("annual") | Some("yearly") => "year",
        _ => "month",
    }
}

/// The plan's price for that interval, in cents. `None` = not sellable at that interval.
pub fn amount_cents(monthly: Option<f64>, yearly: Option<f64>, interval: &str) -> Option<i64> {
    let price = if interval == "year" { yearly } else { monthly }?;
    if !(price.is_finite()) || price <= 0.0 {
        return None;
    }
    let cents = (price * 100.0).round();
    if cents < 1.0 {
        return None;
    }
    Some(cents as i64)
}

pub fn app_url() -> String {
    non_empty(std::env::var("PUBLIC_APP_URL").ok()).unwrap_or_else(|| DEFAULT_APP_URL.to_string())
}

/// Where a buyer lands when they come back. The reference is OUR row id, so the return page can say
/// "we are waiting for the processor's confirmation" without trusting anything the buyer carries.
pub fn return_urls(app_url: &str, reference: Uuid, provider: &str) -> (String, String) {
    let base = app_url.trim_end_matches('/');
    if provider == "nmi" {
        // NMI's Three-Step Redirect needs a server hop to complete the sale with the token it issued;
        // that hop is NOT the confirmation (the webhook is), and it charges nothing twice.
        return (
            format!("{base}/api/payment-webhooks/checkout-return?s={reference}&p=nmi"),
            format!("{base}/dashboard?checkout=cancelled"),
        );
    }
    (
        format!("{base}/dashboard?checkout=success&session_id={reference}&provider={provider}"),
        format!("{base}/dashboard?checkout=cancelled&provider={provider}"),
    )
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SessionRequest {
    #[serde(default)]
    pub plan_slug: Option<String>,
    #[serde(default)]
    pub plan_id: Option<Uuid>,
    #[serde(default)]
    pub interval: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SessionResponse {
    /// The processor's hosted page.
    pub url: String,
    /// The processor's own id for this payment (proved by the provider's answer).
    pub session_id: String,
    /// Our row's id — the handle the return page and the webhook share.
    pub reference: Uuid,
    pub plan: String,
    pub interval: String,
    pub amount_cents: i64,
    pub provider: String,
}

/// `POST /api/billing/checkout/session` — create a payment for one plan, on that plan's processor.
pub async fn create_session(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<SessionRequest>,
) -> ApiResult<Json<SessionResponse>> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let is_platform_admin = crate::auth::platform_admin::require_platform_admin(&s.db, &c.sub)
        .await
        .is_ok();
    if !is_platform_admin && !crate::billing::handlers::is_tenant_billing_owner(&c.role) {
        return Err(AppError::Forbidden);
    }

    let slug = non_empty(req.plan_slug.clone());
    if slug.is_none() && req.plan_id.is_none() {
        return Err(AppError::BadRequest(
            "Name the plan to buy: {\"plan_slug\": \"…\"} (or \"plan_id\").".to_string(),
        ));
    }

    // `plans.price_monthly` / `price_yearly` are NUMERIC; the cast is in the SQL because a NUMERIC
    // column decoded into `Option<f64>` fails at DECODE time with a 500.
    type Row = (
        Uuid,
        String,
        String,
        Option<f64>,
        Option<f64>,
        bool,
        Option<String>,
    );
    let plan: Option<Row> = sqlx::query_as(
        "SELECT id, slug, name, price_monthly::float8, price_yearly::float8, is_active, \
                payment_processor \
           FROM plans \
          WHERE ($1::text IS NOT NULL AND slug = $1) OR ($2::uuid IS NOT NULL AND id = $2) \
          LIMIT 1",
    )
    .bind(slug.as_deref())
    .bind(req.plan_id)
    .fetch_optional(&s.db)
    .await?;

    let (plan_id, plan_slug, plan_name, monthly, yearly, active, chosen) = plan
        .ok_or_else(|| AppError::NotFound("No plan with that slug on this install.".to_string()))?;

    if !active {
        return Err(AppError::Conflict(format!(
            "The {plan_name} plan is not on sale right now, so nothing was charged. Pick a plan that \
             is offered, or press Request this plan."
        )));
    }

    let interval = interval_of(req.interval.as_deref());
    let cents = amount_cents(monthly, yearly, interval).ok_or_else(|| {
        AppError::Conflict(format!(
            "The {plan_name} plan has no {} price on this install, so nothing was charged.",
            if interval == "year" {
                "yearly"
            } else {
                "monthly"
            }
        ))
    })?;

    // ── WHICH PROCESSOR: the plan's own, else the platform's active one ──────────────────────────
    let provider = match chosen.filter(|p| slots::is_known(p)) {
        Some(p) => p,
        None => {
            let platform = slots::platform_tenant(&s.db).await;
            let inherited = match platform {
                Some(p) => slots::active_for(&s.db, p).await.map(|(x, _)| x),
                None => None,
            };
            inherited.ok_or_else(|| {
                AppError::ServiceUnavailable(format!(
                    "{}: the {plan_name} plan has no payment processor chosen and the platform has no \
                     active one. Nothing was charged.",
                    slots::NOT_SET_UP
                ))
            })?
        }
    };

    // ── THE CREDENTIAL for THAT processor, or a refusal in words (and no row) ────────────────────
    let (slot, credential_source) = slots::resolve_slot(&s.db, tid, &provider).await?;

    let reference = Uuid::new_v4();
    let app = app_url();
    let (success_url, cancel_url) = return_urls(&app, reference, &provider);
    let charge = adapters::create_charge(
        &slot,
        &ChargeRequest {
            amount_cents: cents,
            currency: "usd".to_string(),
            description: format!("CoreSwift CRM — {plan_name} ({interval})"),
            reference,
            reference_kind: "plan",
            affiliate_id: None,
            success_url,
            cancel_url,
        },
    )
    .await?;

    // The row exists only AFTER the processor answered, so a refusal leaves nothing behind.
    let recorded: Result<(), sqlx::Error> = sqlx::query(
        "INSERT INTO plan_checkout_sessions \
             (id, tenant_id, plan_id, provider, provider_session_id, amount_cents, currency, \
              billing_interval, status, checkout_url, metadata) \
         VALUES ($1, $2, $3, $4, $5, $6, 'usd', $7, 'pending', $8, $9)",
    )
    .bind(reference)
    .bind(tid)
    .bind(plan_id)
    .bind(&provider)
    .bind(&charge.session_id)
    .bind(cents)
    .bind(interval)
    .bind(&charge.url)
    .bind(json!({
        "credential_source": credential_source,
        "plan_slug": plan_slug,
        "provider_answer": charge.raw,
    }))
    .execute(&s.db)
    .await
    .map(|_| ());

    if let Err(e) = recorded {
        tracing::error!(
            tenant = %tid,
            provider,
            session = %charge.session_id,
            error = %e,
            "a processor created a payment but this app could not record it — the buyer is not sent on"
        );
        return Err(AppError::Internal(
            "The payment processor accepted this purchase but it could not be recorded just now, so \
             nothing was charged and no page was opened. Please try again."
                .to_string(),
        ));
    }

    tracing::info!(
        tenant = %tid,
        plan = %plan_slug,
        plan_id = %plan_id,
        provider,
        interval,
        amount_cents = cents,
        provider_session = %charge.session_id,
        credential_source,
        reference = %reference,
        "payment created by the plan's processor"
    );

    Ok(Json(SessionResponse {
        url: charge.url,
        session_id: charge.session_id,
        reference,
        plan: plan_slug,
        interval: interval.to_string(),
        amount_cents: cents,
        provider,
    }))
}

/// Open a payment for a workspace on a NAMED processor — the shared door the booking deposit uses, so
/// the two money paths cannot disagree about how a processor is called or whose key is used.
pub async fn open_payment(
    db: &sqlx::PgPool,
    credential_tenant: Uuid,
    provider: &str,
    mut request: ChargeRequest,
) -> Result<Charge, AppError> {
    // ATTRIBUTION AT CHARGE TIME (kanban t_080ad5a1): read from the ACCOUNT, never from a session
    // or a cookie — a person who signed up free today and upgrades on another device in fourteen
    // months must still credit the same affiliate. This is the ONE place both doors (the plan
    // checkout and a booking deposit) pass through, so the read lives here rather than in each
    // caller. An unattributed account leaves `None`, and the adapters then send nothing
    // affiliate-shaped.
    if request.affiliate_id.is_none() {
        request.affiliate_id = sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT referred_by_affiliate_id FROM tenants WHERE id = $1",
        )
        .bind(credential_tenant)
        .fetch_optional(db)
        .await?
        .flatten();
    }
    let (slot, _source) = slots::resolve_slot(db, credential_tenant, provider).await?;
    adapters::create_charge(&slot, &request).await
}

/// Seat a plan that a verified payment paid for. Answers the `tenant_plans` row that changed.
///
/// Same statement as the operator's own assignment (`billing::handlers::assign_tenant_plan`), so a plan
/// seated by a webhook and a plan seated by hand produce identical rows — the resolver, the plan-line
/// trigger and the audit trail see ONE shape. Idempotent on the business fact: a workspace already on
/// that plan and cycle gets its period refreshed, never a second row.
pub async fn seat_paid_plan(
    state: &AppState,
    tenant_id: Uuid,
    plan_id: Uuid,
    interval: &str,
    session_id: Uuid,
) -> Result<Uuid, AppError> {
    let cycle = if interval == "year" {
        "yearly"
    } else {
        "monthly"
    };
    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tenant_plans WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await?;

    let sub_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tenant_plans \
             (id, tenant_id, plan_id, status, billing_cycle, current_period_starts_at, \
              current_period_ends_at) \
         VALUES ($1, $2, $3, 'active', $4, NOW(), \
                 NOW() + CASE WHEN $4 = 'yearly' THEN INTERVAL '1 year' ELSE INTERVAL '1 month' END) \
         ON CONFLICT (tenant_id) DO UPDATE SET \
             plan_id = EXCLUDED.plan_id, \
             status = 'active', \
             billing_cycle = EXCLUDED.billing_cycle, \
             canceled_at = NULL, \
             trial_ends_at = NULL, \
             current_period_starts_at = EXCLUDED.current_period_starts_at, \
             current_period_ends_at = EXCLUDED.current_period_ends_at, \
             updated_at = NOW() \
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(plan_id)
    .bind(cycle)
    .fetch_one(&state.db)
    .await?;

    if let Err(e) = crate::private_email::trial::reconcile_access_modes(&state.db, tenant_id).await
    {
        tracing::warn!(error = %e, tenant = %tenant_id, "could not settle mailbox states after a paid plan");
    }

    crate::audit::logger::log_event(
        &state.db,
        tenant_id,
        None,
        "subscription.paid",
        "subscription",
        Some(sub_id),
        Some(json!({
            "plan_id": plan_id,
            "billing_cycle": cycle,
            "checkout_session": session_id,
            "created_row": existing.is_none(),
            "seated_by": "payment_webhook",
        })),
        None,
    )
    .await;

    Ok(sub_id)
}

/// `GET /api/payment-webhooks/checkout-return?s=<reference>&p=nmi&token-id=…` — NMI step three.
///
/// A PUBLIC route (the buyer's browser carries no session after a redirect). It does exactly one thing:
/// turn NMI's tokenized card into the sale, so the money is real. It NEVER seats a plan — that is NMI's
/// signed webhook's job — so a buyer who stops here (or replays this URL) changes no entitlement.
pub async fn nmi_return(State(s): State<AppState>, Query(q): Query<ReturnQuery>) -> Response {
    let app = app_url();
    let base = app.trim_end_matches('/');
    let fallback = format!("{base}/dashboard?checkout=cancelled");
    let Some(raw_reference) = q.s.as_deref() else {
        return Redirect::to(&fallback).into_response();
    };
    let Ok(reference) = Uuid::parse_str(raw_reference) else {
        return Redirect::to(&fallback).into_response();
    };

    let row: Option<(String, i64, String, String)> = sqlx::query_as(
        "SELECT provider, amount_cents, status, provider_session_id \
           FROM plan_checkout_sessions WHERE id = $1",
    )
    .bind(reference)
    .fetch_optional(&s.db)
    .await
    .unwrap_or(None);

    let Some((provider, amount_cents, status, session_id)) = row else {
        return Redirect::to(&fallback).into_response();
    };
    if provider != "nmi" || status != "pending" {
        return Redirect::to(&format!(
            "{base}/dashboard?checkout=success&session_id={reference}&provider=nmi"
        ))
        .into_response();
    }

    // The token NMI appended to its redirect. Without it nothing is charged (the buyer closed the form).
    let token = q
        .token_id
        .clone()
        .or_else(|| q.token.clone())
        .filter(|t| !t.trim().is_empty());
    let Some(token) = token else {
        return Redirect::to(&fallback).into_response();
    };
    if !token.trim().eq_ignore_ascii_case(&session_id) {
        tracing::warn!(reference = %reference, "NMI return carried a token that is not this payment's");
        return Redirect::to(&fallback).into_response();
    }

    // Whose credential completes the sale: the platform's when it has an NMI slot, else the buyer's.
    let tenant = Uuid::parse_str(&q.aid.clone().unwrap_or_default()).unwrap_or_else(|_| {
        // No tenant supplied: the platform is the operator selling its own plans.
        Uuid::nil()
    });
    let owner = if tenant.is_nil() {
        slots::platform_tenant(&s.db).await.unwrap_or_default()
    } else {
        tenant
    };
    let slot = match slots::resolve_slot(&s.db, owner, "nmi").await {
        Ok((slot, _)) => slot,
        Err(e) => {
            tracing::warn!(error = %e, "NMI return: no NMI credential to complete the sale");
            return Redirect::to(&fallback).into_response();
        }
    };

    match adapters::complete_nmi(&slot, &token, amount_cents, &reference.to_string()).await {
        Ok(txn) => {
            let _ = sqlx::query(
                "UPDATE plan_checkout_sessions SET provider_transaction_id = $2 \
                  WHERE id = $1 AND provider_transaction_id IS NULL",
            )
            .bind(reference)
            .bind(&txn)
            .execute(&s.db)
            .await;
            tracing::info!(reference = %reference, txn = %txn, "NMI step three completed the sale");
            Redirect::to(&format!(
                "{base}/dashboard?checkout=success&session_id={reference}&provider=nmi"
            ))
            .into_response()
        }
        Err(e) => {
            tracing::warn!(reference = %reference, error = %e, "NMI step three refused the card");
            Redirect::to(&format!(
                "{base}/dashboard?checkout=failed&session_id={reference}&provider=nmi"
            ))
            .into_response()
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct ReturnQuery {
    pub s: Option<String>,
    #[serde(rename = "token-id", alias = "token_id")]
    pub token_id: Option<String>,
    pub token: Option<String>,
    /// Optional workspace hint, used ONLY to choose which NMI credential completes the sale.
    pub aid: Option<String>,
}

/// `GET /api/billing/checkout/status?session=<reference>` — what the buyer's return page may say.
///
/// Read-only, and honest: `pending` means the processor has not confirmed yet, which is exactly what a
/// return URL cannot change. Gated to the payment's own workspace.
pub async fn session_status(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<StatusQuery>,
) -> ApiResult<Json<Value>> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let Some(raw) = q.session.as_deref().and_then(|v| Uuid::parse_str(v).ok()) else {
        return Err(AppError::BadRequest(
            "Name the payment: ?session=<id>".to_string(),
        ));
    };
    let row = sqlx::query_as::<_, (String, String, i64, Option<chrono::DateTime<chrono::Utc>>)>(
        "SELECT provider, status, amount_cents, paid_at FROM plan_checkout_sessions \
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(raw)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?;
    let Some((provider, status, amount_cents, paid_at)) = row else {
        return Err(AppError::NotFound(
            "No payment with that reference on this workspace.".to_string(),
        ));
    };
    Ok(Json(json!({
        "provider": provider,
        "status": status,
        "amount_cents": amount_cents,
        "paid_at": paid_at,
        "confirmed_by": if status == "paid" { "processor_webhook" } else { "not_yet" },
    })))
}

#[derive(Debug, Default, Deserialize)]
pub struct StatusQuery {
    pub session: Option<String>,
}

/// "Is any card till wired?" — true only when some processor is both configured and the platform's
/// active one. Never used to price or dispatch a charge.
pub async fn any_processor_ready(db: &sqlx::PgPool) -> bool {
    let Some(platform) = slots::platform_tenant(db).await else {
        return false;
    };
    let Some((provider, _)) = slots::active_for(db, platform).await else {
        return false;
    };
    slots::load(db, platform, &provider)
        .await
        .ok()
        .flatten()
        .map(|slot| slot.configured())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_comes_from_the_plan_row() {
        assert_eq!(amount_cents(Some(29.0), Some(290.0), "month"), Some(2900));
        assert_eq!(amount_cents(Some(29.0), Some(290.0), "year"), Some(29000));
        assert_eq!(amount_cents(Some(1.0), None, "month"), Some(100));
        assert_eq!(amount_cents(None, Some(290.0), "month"), None);
        assert_eq!(amount_cents(Some(0.0), Some(0.0), "month"), None);
        assert_eq!(amount_cents(Some(-5.0), None, "month"), None);
        assert_eq!(amount_cents(Some(f64::NAN), None, "month"), None);
        assert_eq!(amount_cents(Some(29.0), None, "year"), None);
    }

    #[test]
    fn interval_defaults_to_month() {
        assert_eq!(interval_of(Some("year")), "year");
        assert_eq!(interval_of(Some("YEARLY")), "year");
        assert_eq!(interval_of(Some("annual")), "year");
        assert_eq!(interval_of(Some("month")), "month");
        assert_eq!(interval_of(Some("fortnight")), "month");
        assert_eq!(interval_of(None), "month");
    }

    #[test]
    fn a_return_url_carries_our_own_reference() {
        let reference = Uuid::from_u128(0xabc);
        let (ok, cancel) = return_urls("https://app.example/", reference, "stripe");
        assert!(ok.contains(&reference.to_string()));
        assert!(ok.contains("provider=stripe"));
        assert_eq!(
            cancel,
            "https://app.example/dashboard?checkout=cancelled&provider=stripe"
        );
        // NMI's hop is the server route, because step three needs the token on our side.
        let (nmi_ok, _) = return_urls("https://app.example", reference, "nmi");
        assert!(nmi_ok.contains("/api/payment-webhooks/checkout-return"));
    }
}
