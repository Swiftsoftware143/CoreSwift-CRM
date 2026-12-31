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
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::billing::rails::{self, Rail};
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
    if provider == "paypal" {
        // PayPal sends the buyer's browser back with `?token=<order id>&PayerID=…` appended to this
        // URL. The hop CAPTURES the approved order server-side (that is what moves the money) and
        // never seats a plan: PayPal's verified webhook does that, exactly as NMI's does.
        return (
            format!("{base}/api/payment-webhooks/paypal-return?s={reference}"),
            format!("{base}/dashboard?checkout=cancelled&rail=paypal"),
        );
    }
    if provider == "nmi" {
        // NMI's Three-Step Redirect needs a server hop to complete the sale with the token it issued;
        // that hop is NOT the confirmation (the webhook is), and it charges nothing twice.
        return (
            format!("{base}/api/payment-webhooks/checkout-return?s={reference}&p=nmi"),
            format!("{base}/dashboard?checkout=cancelled"),
        );
    }
    (
        format!("{base}/dashboard?checkout=success&session_id={reference}&rail=card"),
        format!("{base}/dashboard?checkout=cancelled&rail=card"),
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
    /// WHICH RAIL the buyer chose at the till: "card" or "paypal". Required — a purchase never
    /// silently picks a rail, and PayPal is never the default (the card discount is how the
    /// business recovers card cost, so PayPal pays list).
    #[serde(default)]
    pub rail: Option<String>,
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
    /// WHAT IS CHARGED on the chosen rail (card = list − 5%, paypal = list).
    pub amount_cents: i64,
    /// The list price this purchase was quoted at, and the discount given off it.
    pub list_cents: i64,
    pub discount_cents: i64,
    /// The rail chosen at the till: "card" or "paypal".
    pub rail: String,
    /// The processor key that took the money. A back-office fact: the page never prints it.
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
    // Money is read in CENTS straight from the NUMERIC column (`price × 100`), so the plan price
    // never passes through a binary float on its way to a charge or a list price.
    type Row = (Uuid, String, String, bool, Option<String>, i64, i64);
    let plan: Option<Row> = sqlx::query_as(
        "SELECT id, slug, name, is_active, payment_processor, \
                round(COALESCE(price_monthly, 0) * 100)::bigint, \
                round(COALESCE(price_yearly, 0) * 100)::bigint \
           FROM plans \
          WHERE ($1::text IS NOT NULL AND slug = $1) OR ($2::uuid IS NOT NULL AND id = $2) \
          LIMIT 1",
    )
    .bind(slug.as_deref())
    .bind(req.plan_id)
    .fetch_optional(&s.db)
    .await?;

    let (plan_id, plan_slug, plan_name, active, chosen, monthly_cents, yearly_cents) = plan
        .ok_or_else(|| AppError::NotFound("No plan with that slug on this install.".to_string()))?;

    if !active {
        return Err(AppError::Conflict(format!(
            "The {plan_name} plan is not on sale right now, so nothing was charged. Pick a plan that \
             is offered, or press Request this plan."
        )));
    }

    // ── THE RAIL IS CHOSEN AT THE TILL ──────────────────────────────────────────────────────────
    // No cookie, no remembered preference, no default. A purchase that does not say how it is paying
    // is refused in words, before anything is created.
    let rail = req.rail.as_deref().and_then(Rail::parse).ok_or_else(|| {
        AppError::BadRequest(
            "Choose how you are paying — by card, or with PayPal — then try again. Nothing was \
                 charged."
                .to_string(),
        )
    })?;

    let interval = interval_of(req.interval.as_deref());
    // TODAY'S PRICE, in exact cents straight from the NUMERIC column — this is what the card rail
    // charges and what the list price is derived from.
    let cents = if interval == "year" {
        yearly_cents
    } else {
        monthly_cents
    };
    if cents <= 0 {
        return Err(AppError::Conflict(format!(
            "The {plan_name} plan has no {} price on this install, so nothing was charged.",
            if interval == "year" {
                "yearly"
            } else {
                "monthly"
            }
        )));
    }

    // WHAT THIS BUYER PAYS: card = list − 5% (= today's price), paypal = list. One function, one
    // place, integer cents — `plans.price_monthly` is untouched.
    let prices = rails::prices_for(rail, cents);

    // ── WHICH PROCESSOR: the rail decides first ─────────────────────────────────────────────────
    // The PayPal rail is its own slot; a card purchase uses the plan's own card processor, else the
    // platform's active one. A plan can never name PayPal as its processor (`slots::is_known`).
    let provider = if rail == Rail::Paypal {
        slots::PAYPAL.to_string()
    } else {
        match chosen.filter(|p| slots::is_known(p)) {
            Some(p) => p,
            None => {
                // The platform's own choice, read in the service scope: a buyer's request cannot
                // see the operator's setting row through RLS.
                let inherited = slots::platform_active(&s.db).await;
                inherited.ok_or_else(|| {
                    AppError::ServiceUnavailable(format!(
                        "{}: the {plan_name} plan has no payment processor chosen and the platform \
                         has no active one. Nothing was charged.",
                        slots::NOT_SET_UP
                    ))
                })?
            }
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
            // WHAT THE RAIL CHARGES — the card price (list − 5%) or the list price on PayPal.
            amount_cents: prices.charged_cents,
            currency: "usd".to_string(),
            description: format!("CoreSwift CRM — {plan_name} ({interval})"),
            reference,
            reference_kind: "plan",
            affiliate_id: None,
            store_card: false,
            success_url,
            cancel_url,
        },
    )
    .await?;

    // The row exists only AFTER the processor answered, so a refusal leaves nothing behind.
    let recorded: Result<(), sqlx::Error> = sqlx::query(
        // THE SALE RECORD carries the rail and the discount, not just the amount — so a later
        // reconciliation can answer "what did this PayPal customer pay, and why".
        "INSERT INTO plan_checkout_sessions \
             (id, tenant_id, plan_id, provider, rail, provider_session_id, amount_cents, \
              list_amount_cents, discount_cents, currency, billing_interval, status, checkout_url, \
              metadata) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'usd', $10, 'pending', $11, $12)",
    )
    .bind(reference)
    .bind(tid)
    .bind(plan_id)
    .bind(&provider)
    .bind(&provider)
    .bind(&charge.session_id)
    .bind(prices.charged_cents)
    .bind(prices.list_cents)
    .bind(prices.discount_cents)
    .bind(interval)
    .bind(&charge.url)
    .bind(json!({
        "credential_source": credential_source,
        "plan_slug": plan_slug,
        "rail": rail.as_str(),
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
        rail = rail.as_str(),
        list_cents = prices.list_cents,
        discount_cents = prices.discount_cents,
        amount_cents = prices.charged_cents,
        provider_session = %charge.session_id,
        credential_source,
        reference = %reference,
        "payment created at the till"
    );

    Ok(Json(SessionResponse {
        url: charge.url,
        session_id: charge.session_id,
        reference,
        plan: plan_slug,
        interval: interval.to_string(),
        amount_cents: prices.charged_cents,
        list_cents: prices.list_cents,
        discount_cents: prices.discount_cents,
        rail: rail.as_str().to_string(),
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
        // The attribution is stored on the (person, product) pair (kanban t_18083483): read the
        // `coreswift` row for the account's owner address. The account column is only a mirror for
        // an account that predates the pair table, so it is the fallback, never the source.
        request.affiliate_id = sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT COALESCE( \
                 (SELECT aa.affiliate_id \
                    FROM affiliate_attributions aa \
                    JOIN users u ON u.tenant_id = $1 AND u.role = 'owner' \
                   WHERE aa.person_email = lower(u.email) \
                     AND aa.product = 'coreswift' \
                   LIMIT 1), \
                 (SELECT t.referred_by_affiliate_id FROM tenants t WHERE t.id = $1))",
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

// ── THE SCREEN A BUYER LANDS ON AFTER A PAYMENT ────────────────────────────────────────────────
//
// A buyer is sent back to `/api/payment-webhooks/checkout-return` (card, NMI step three) or
// `/api/payment-webhooks/paypal-return` (PayPal step three) with NO session. Until now both hops
// answered a silent 302 to the console, so the only truthful thing the buyer saw was whatever the
// signed-in dashboard decided to toast — a signed-out buyer landing there saw a bare login, and a
// refunded/refused card got no sentence at all (kanban t_67cbda87). Each hop now renders its own
// 200 screen: what happened, what happens next, and the one link that continues the journey. The
// page is self-contained (no asset is fetched) so it paints even when the console is a login wall.
pub(crate) const SCREEN_HEAD: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<title>TITLE</title>
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="robots" content="noindex">
<style>
body{font-family:system-ui,-apple-system,'Segoe UI',Roboto,sans-serif;background:#f6f7fb;margin:0;padding:40px 16px;color:#111827}
.wrap{max-width:620px;margin:0 auto;background:#fff;border:1px solid #e5e7eb;border-radius:14px;padding:28px}
.dot{display:inline-block;width:10px;height:10px;border-radius:50%;margin-right:8px}
h1{font-size:24px;margin:0 0 10px}
.lead{font-size:16px;color:#374151;margin:0 0 18px}
ol{margin:0 0 22px;padding-left:20px;color:#374151;font-size:14px;line-height:1.6}
.btn{display:inline-block;background:ACCENT;color:#fff;text-decoration:none;font-weight:600;padding:11px 18px;border-radius:9px}
.note{color:#6b7280;font-size:12px;margin:16px 0 0}
</style></head><body><div class="wrap">"#;

pub(crate) fn esc_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `$12.34` from cents.
pub fn money(cents: i64) -> String {
    format!("${}.{:02}", cents / 100, (cents % 100).abs())
}

/// The whole buyer-facing page as markup. Split from [`render_page`] so the markup itself is
/// unit-testable without an HTTP response.
pub(crate) fn page_html(
    title: &str,
    heading: &str,
    lead: &str,
    items: &[String],
    href: &str,
    cta: &str,
    ok: bool,
) -> String {
    let accent = if ok { "#15803d" } else { "#b45309" };
    let list: String = items
        .iter()
        .map(|i| format!("<li>{}</li>", esc_html(i)))
        .collect();
    format!(
        "{head}<div class=\"dot\" style=\"background:{accent}\"></div>\
         <h1>{heading}</h1><p class=\"lead\">{lead}</p>\
         <ol>{list}</ol><a class=\"btn\" href=\"{href}\">{cta}</a>\
         <p class=\"note\">CoreSwift</p></div></body></html>",
        head = SCREEN_HEAD
            .replace("TITLE", &esc_html(title))
            .replace("ACCENT", accent),
        accent = accent,
        heading = esc_html(heading),
        lead = esc_html(lead),
        list = list,
        href = esc_html(href),
        cta = esc_html(cta),
    )
}

/// A 200 screen at the end of a payment's browser return hop. Never a redirect to a login wall and
/// never a bare JSON body: the buyer who just paid is answered in a sentence, on the spot.
pub(crate) fn render_page(
    title: &str,
    heading: &str,
    lead: &str,
    items: &[String],
    href: &str,
    cta: &str,
    ok: bool,
) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        page_html(title, heading, lead, items, href, cta, ok),
    )
        .into_response()
}

pub(crate) fn item(s: &str) -> Vec<String> {
    vec![s.to_string()]
}

/// `GET /api/payment-webhooks/checkout-return?s=<reference>&p=nmi&token-id=…` — NMI step three.
///
/// A PUBLIC route (the buyer's browser carries no session after a redirect). It does exactly one thing:
/// turn NMI's tokenized card into the sale, so the money is real. It NEVER seats a plan — that is NMI's
/// signed webhook's job — so a buyer who stops here (or replays this URL) changes no entitlement.
/// Every arm ends on a 200 screen that says what happened and what happens next.
pub async fn nmi_return(State(s): State<AppState>, Query(q): Query<ReturnQuery>) -> Response {
    let app = app_url();
    let base = app.trim_end_matches('/');
    let dashboard = format!("{base}/dashboard?tab=billing");
    let unknown = || {
        render_page(
            "Payment not completed — CoreSwift",
            "We could not find that payment",
            "This link does not match a payment we have a record of, so opening it charged nothing.",
            &item("If you completed a purchase, the payment and its receipt appear under Plans & Billing in your dashboard."),
            &dashboard,
            "Open your dashboard",
            false,
        )
    };
    let Some(raw_reference) = q.s.as_deref() else {
        return unknown();
    };
    let Ok(reference) = Uuid::parse_str(raw_reference) else {
        return unknown();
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
        return unknown();
    };
    if provider != "nmi" {
        // Not a card purchase: this row belongs to another rail, which has its own return page.
        return render_page(
            "Payment not completed — CoreSwift",
            "This link is not a card payment",
            "Opening this page charged nothing. This purchase was paid a different way and is handled on its own page.",
            &item("Your dashboard shows the status of the purchase and its receipt."),
            &dashboard,
            "Open your dashboard",
            false,
        );
    }
    if status == "paid" {
        return render_page(
            "Payment received — thank you",
            "Payment received — thank you",
            &format!(
                "We have your card payment of {} for your plan. There is nothing more to pay.",
                money(amount_cents)
            ),
            &[
                "Your plan is active. The receipt is in your dashboard under Plans & Billing."
                    .to_string(),
                "A copy of the receipt is emailed to the address on your account.".to_string(),
            ],
            &format!("{base}/dashboard?checkout=success&session_id={reference}&rail=card"),
            "Open your dashboard",
            true,
        );
    }
    if status != "pending" {
        return render_page(
            "Payment not completed — CoreSwift",
            "This payment did not go through",
            "Nothing was charged for it, and your plan has not changed.",
            &item("You can start again from Plans & Billing in your dashboard."),
            &dashboard,
            "Open your dashboard",
            false,
        );
    }

    // The token NMI appended to its redirect. Without it nothing is charged (the buyer closed the form).
    let token = q
        .token_id
        .clone()
        .or_else(|| q.token.clone())
        .filter(|t| !t.trim().is_empty());
    let Some(token) = token else {
        return render_page(
            "Payment not completed — CoreSwift",
            "Payment not completed — your card was not charged",
            "The card form was closed before the card was confirmed, so nothing was charged.",
            &item("Your account has not changed. You can start again from Plans & Billing in your dashboard."),
            &dashboard,
            "Open your dashboard",
            false,
        );
    };
    if !token.trim().eq_ignore_ascii_case(&session_id) {
        tracing::warn!(reference = %reference, "NMI return carried a token that is not this payment's");
        return render_page(
            "Payment not completed — CoreSwift",
            "Payment not completed — your card was not charged",
            "This link does not match the payment it came from, so the card was not charged.",
            &item("Your account has not changed. You can start again from Plans & Billing in your dashboard."),
            &dashboard,
            "Open your dashboard",
            false,
        );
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
            return render_page(
                "Payment not completed — CoreSwift",
                "We could not complete the card payment",
                "Card payments are not available on this account right now, so nothing was charged and your plan has not changed.",
                &item("Please try again later, or contact support from your dashboard."),
                &dashboard,
                "Open your dashboard",
                false,
            );
        }
    };

    match adapters::complete_nmi(&slot, &token, amount_cents, &reference.to_string()).await {
        Ok(sale) => {
            let txn = sale.txn_id;
            let _ = sqlx::query(
                "UPDATE plan_checkout_sessions SET provider_transaction_id = $2 \
                  WHERE id = $1 AND provider_transaction_id IS NULL",
            )
            .bind(reference)
            .bind(&txn)
            .execute(&s.db)
            .await;
            tracing::info!(reference = %reference, txn = %txn, "NMI step three completed the sale");
            render_page(
                "Payment received — thank you",
                "Payment received — thank you",
                &format!(
                    "Your card payment of {} went through. Here is what happens next:",
                    money(amount_cents)
                ),
                &[
                    "Your plan switches on as soon as the bank's confirmation reaches us — usually within a minute or two.".to_string(),
                    "A receipt is emailed to the address on your account.".to_string(),
                    "Open your dashboard to see your plan and the receipt under Plans & Billing.".to_string(),
                ],
                &format!("{base}/dashboard?checkout=success&session_id={reference}&rail=card"),
                "Open your dashboard",
                true,
            )
        }
        Err(e) => {
            tracing::warn!(reference = %reference, error = %e, "NMI step three refused the card");
            render_page(
                "Payment not completed — CoreSwift",
                "Payment not completed",
                "The card payment did not go through, so nothing more will be charged from this page.",
                &[
                    "Your plan has not been changed.".to_string(),
                    "If your bank shows a pending hold it will drop off; if a charge does appear it is shown in your dashboard.".to_string(),
                    "You can try again from Plans & Billing in your dashboard, or use a different card.".to_string(),
                ],
                &format!("{base}/dashboard?checkout=failed&session_id={reference}&rail=card"),
                "Open your dashboard",
                false,
            )
        }
    }
}

/// `GET /api/payment-webhooks/paypal-return?s=<reference>&token=<order id>&PayerID=…` — PayPal step
/// three, the twin of `nmi_return`.
///
/// The hop CAPTURES the order the buyer approved on PayPal's page (that is the call that moves the
/// money), using this app's own credential and the order id this app itself created. It never seats a
/// plan — PayPal's VERIFIED webhook does that — so a replayed return URL grants nothing. A buyer who
/// refreshes the page is answered as the sale it already is (`ORDER_ALREADY_CAPTURED`) — and every
/// arm ends on a 200 screen of its own, never a redirect into a login wall.
pub async fn paypal_return(State(s): State<AppState>, Query(q): Query<ReturnQuery>) -> Response {
    let app = app_url();
    let base = app.trim_end_matches('/');
    let dashboard = format!("{base}/dashboard?tab=billing");
    let unknown = || {
        render_page(
            "Payment not completed — CoreSwift",
            "We could not find that payment",
            "This link does not match a payment we have a record of, so opening it charged nothing.",
            &item("If you completed a purchase, the payment and its receipt appear under Plans & Billing in your dashboard."),
            &dashboard,
            "Open your dashboard",
            false,
        )
    };
    let Some(reference) = q.s.as_deref().and_then(|v| Uuid::parse_str(v).ok()) else {
        return unknown();
    };
    type Row = (Uuid, String, i64, String, String);
    let row: Option<Row> = sqlx::query_as(
        "SELECT tenant_id, provider, amount_cents, status, provider_session_id \
           FROM plan_checkout_sessions WHERE id = $1",
    )
    .bind(reference)
    .fetch_optional(&s.db)
    .await
    .unwrap_or(None);

    let Some((tenant_id, provider, amount_cents, status, session_id)) = row else {
        return unknown();
    };
    if provider != slots::PAYPAL {
        // Not a PayPal purchase: this row belongs to another rail, which has its own return page.
        return render_page(
            "Payment not completed — CoreSwift",
            "This link is not a PayPal payment",
            "Opening this page charged nothing. This purchase was paid a different way and is handled on its own page.",
            &item("Your dashboard shows the status of the purchase and its receipt."),
            &dashboard,
            "Open your dashboard",
            false,
        );
    }
    if status == "paid" {
        return render_page(
            "Payment received — thank you",
            "Payment received — thank you",
            &format!(
                "We have your PayPal payment of {} for your plan. There is nothing more to pay.",
                money(amount_cents)
            ),
            &[
                "Your plan is active. The receipt is in your dashboard under Plans & Billing."
                    .to_string(),
                "A copy of the receipt is emailed to the address on your account.".to_string(),
            ],
            &format!("{base}/dashboard?checkout=success&session_id={reference}&rail=paypal"),
            "Open your dashboard",
            true,
        );
    }
    if status != "pending" {
        return render_page(
            "Payment not completed — CoreSwift",
            "This payment did not go through",
            "Nothing was charged for it, and your plan has not changed.",
            &item("You can start again from Plans & Billing in your dashboard."),
            &dashboard,
            "Open your dashboard",
            false,
        );
    }

    let Some(order_id) = q.token.clone().filter(|t| !t.trim().is_empty()) else {
        return render_page(
            "Payment not completed — CoreSwift",
            "Payment not completed — you did not approve it",
            "The PayPal payment was not approved, so nothing was charged.",
            &item("Your account has not changed. You can start again from Plans & Billing in your dashboard."),
            &format!("{base}/dashboard?checkout=cancelled&rail=paypal"),
            "Open your dashboard",
            false,
        );
    };
    if !order_id.trim().eq_ignore_ascii_case(&session_id) {
        tracing::warn!(reference = %reference, "PayPal return carried an order that is not this payment's");
        return render_page(
            "Payment not completed — CoreSwift",
            "Payment not completed — nothing was charged",
            "This link does not match the payment it came from, so no money was taken.",
            &item("Your account has not changed. You can start again from Plans & Billing in your dashboard."),
            &format!("{base}/dashboard?checkout=cancelled&rail=paypal"),
            "Open your dashboard",
            false,
        );
    }

    let slot = match slots::resolve_slot(&s.db, tenant_id, slots::PAYPAL).await {
        Ok((slot, _)) => slot,
        Err(e) => {
            tracing::warn!(error = %e, "PayPal return: no PayPal credential to capture the sale");
            return render_page(
                "Payment not completed — CoreSwift",
                "We could not complete the PayPal payment",
                "PayPal is not connected on this account right now, so no money was taken and your plan has not changed.",
                &item("Please contact support from your dashboard."),
                &dashboard,
                "Open your dashboard",
                false,
            );
        }
    };

    match adapters::capture_paypal(&slot, &order_id).await {
        Ok((state, captured, capture_id)) if state == "COMPLETED" => {
            if captured != amount_cents {
                tracing::warn!(
                    reference = %reference,
                    expected = amount_cents,
                    captured,
                    "PayPal captured a different amount than the quote — inspect this sale"
                );
            }
            let _ = sqlx::query(
                "UPDATE plan_checkout_sessions SET provider_transaction_id = $2 \
                  WHERE id = $1 AND provider_transaction_id IS NULL",
            )
            .bind(reference)
            .bind(&capture_id)
            .execute(&s.db)
            .await;
            tracing::info!(
                reference = %reference,
                capture = %capture_id,
                amount_cents = captured,
                "PayPal step three captured the sale"
            );
            render_page(
                "Payment received — thank you",
                "Payment received — thank you",
                &format!(
                    "Your PayPal payment of {} went through. Here is what happens next:",
                    money(amount_cents)
                ),
                &[
                    "Your plan switches on as soon as PayPal's confirmation reaches us — usually within a minute or two.".to_string(),
                    "A receipt is emailed to the address on your account.".to_string(),
                    "Open your dashboard to see your plan and the receipt under Plans & Billing.".to_string(),
                ],
                &format!("{base}/dashboard?checkout=success&session_id={reference}&rail=paypal"),
                "Open your dashboard",
                true,
            )
        }
        Ok((state, _, _)) => {
            tracing::warn!(reference = %reference, state = %state, "PayPal did not complete the capture");
            render_page(
                "Payment not completed — CoreSwift",
                "PayPal did not complete the payment",
                "PayPal did not finish the capture, so nothing more will be charged from this page.",
                &[
                    "Your plan has not been changed.".to_string(),
                    "If PayPal shows a payment on your account it is returned automatically, and it will show in your dashboard.".to_string(),
                    "You can try again from Plans & Billing in your dashboard.".to_string(),
                ],
                &format!("{base}/dashboard?checkout=failed&session_id={reference}&rail=paypal"),
                "Open your dashboard",
                false,
            )
        }
        Err(e) => {
            tracing::warn!(reference = %reference, error = %e, "PayPal refused the capture");
            render_page(
                "Payment not completed — CoreSwift",
                "PayPal did not complete the payment",
                "We could not confirm the PayPal capture, so nothing more will be charged from this page.",
                &[
                    "Your plan has not been changed.".to_string(),
                    "If PayPal shows a payment on your account it is returned automatically, and it will show in your dashboard.".to_string(),
                    "You can try again from Plans & Billing in your dashboard.".to_string(),
                ],
                &format!("{base}/dashboard?checkout=failed&session_id={reference}&rail=paypal"),
                "Open your dashboard",
                false,
            )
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
    type SaleRow = (
        String,
        String,
        i64,
        i64,
        i64,
        Option<chrono::DateTime<chrono::Utc>>,
    );
    let row: Option<SaleRow> = sqlx::query_as(
        "SELECT CASE WHEN rail = 'paypal' THEN 'paypal' ELSE 'card' END, status, amount_cents, \
                COALESCE(list_amount_cents, amount_cents), COALESCE(discount_cents, 0), paid_at \
           FROM plan_checkout_sessions WHERE id = $1 AND tenant_id = $2",
    )
    .bind(raw)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?;
    let Some((rail, status, amount_cents, list_cents, discount_cents, paid_at)) = row else {
        return Err(AppError::NotFound(
            "No payment with that reference on this account.".to_string(),
        ));
    };
    // THE RECEIPT SAYS WHAT THE BUYER PAID AND ON WHICH RAIL — never the gateway's name, which is a
    // back-office fact (David, 2026-12-11). The rail is `card` or `paypal`: the two buttons they saw.
    Ok(Json(json!({
        "rail": rail,
        "status": status,
        "amount_cents": amount_cents,
        "list_cents": list_cents,
        "discount_cents": discount_cents,
        "paid_at": paid_at,
        "confirmed": status == "paid",
    })))
}

#[derive(Debug, Default, Deserialize)]
pub struct StatusQuery {
    pub session: Option<String>,
}

/// "Is the PayPal rail open?" — true only when THIS install holds a PayPal credential AND the webhook
/// id that lets a delivery be verified. Without both, the till offers no PayPal button: a rail that
/// cannot complete a sale is not offered (David, 2026-12-11).
pub async fn paypal_ready(db: &sqlx::PgPool) -> bool {
    // The PayPal slot lives on the PLATFORM workspace; a buyer's request is tenant-scoped, so this
    // must be read in the service scope or it answers "not open" for every real customer.
    let Some(slot) = slots::load_platform(db, slots::PAYPAL).await else {
        return false;
    };
    if !slot.configured() || !slot.api_key.contains(':') {
        return false;
    }
    slot.metadata
        .get("webhook_id")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || slot
            .secret("webhook_id")
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
}

/// "Is any card till wired?" — true only when some processor is both configured and the platform's
/// active one. Never used to price or dispatch a charge.
pub async fn any_processor_ready(db: &sqlx::PgPool) -> bool {
    let Some(provider) = slots::platform_active(db).await else {
        return false;
    };
    slots::load_platform(db, &provider)
        .await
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
        // A BUYER'S RETURN URL NAMES THE RAIL, NEVER THE GATEWAY (David, 2026-12-11): the provider is
        // a back-office fact, and a name in the address bar is a leak into screenshots, history and
        // nginx logs. The receipt reads the sale back from the server instead.
        assert!(ok.contains("rail=card"));
        assert!(!ok.contains("provider="));
        assert!(!ok.contains("stripe"));
        assert_eq!(
            cancel,
            "https://app.example/dashboard?checkout=cancelled&rail=card"
        );
        // NMI's hop is the server route, because step three needs the token on our side.
        let (nmi_ok, nmi_cancel) = return_urls("https://app.example", reference, "nmi");
        assert!(nmi_ok.contains("/api/payment-webhooks/checkout-return"));
        assert!(!nmi_ok.contains("stripe"));
        assert_eq!(
            nmi_cancel,
            "https://app.example/dashboard?checkout=cancelled"
        );
        // PayPal's hop returns through its own capture route, and its cancel URL names the rail only.
        let (pp_ok, pp_cancel) = return_urls("https://app.example", reference, "paypal");
        assert!(pp_ok.contains("/api/payment-webhooks/paypal-return"));
        assert_eq!(
            pp_cancel,
            "https://app.example/dashboard?checkout=cancelled&rail=paypal"
        );
    }

    #[test]
    fn the_return_screen_is_a_whole_page_and_escapes_what_it_shows() {
        let html = page_html(
            "Payment received — thank you",
            "Payment received",
            "We have your payment of $9.99.",
            &["Your plan switches on shortly.".to_string()],
            "https://app.example/dashboard?checkout=success&session_id=x",
            "Open your dashboard",
            true,
        );
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("<title>Payment received — thank you</title>"));
        assert!(html.contains("<h1>Payment received</h1>"));
        assert!(html.contains("<li>Your plan switches on shortly.</li>"));
        assert!(html
            .contains("href=\"https://app.example/dashboard?checkout=success&amp;session_id=x\""));
        assert!(html.contains("<style>"));
        // a refusal is a different colour but the same whole page — never a bare string
        let refused = page_html(
            "t",
            "<script>alert(1)</script>",
            "x",
            &[],
            "/d",
            "Open",
            false,
        );
        assert!(!refused.contains("<script>"));
        assert!(refused.contains("&lt;script&gt;"));
    }

    #[test]
    fn money_reads_as_dollars_and_cents() {
        assert_eq!(money(500), "$5.00");
        assert_eq!(money(12345), "$123.45");
    }
}
