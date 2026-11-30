//! Card checkout for THIS install's own plans.
//!
//! Why this exists (kanban t_da0e10b9): "every paid plan's payment page answers 404 — buyers cannot
//! actually pay". The only money arm this app had was a per-plan hosted link (`plans.checkout_url`),
//! and on this install every link was empty or dead. The surface that turns a buyer's click into a
//! charge therefore has to exist IN the product, priced from the plan row we already hold, so the
//! operator's only job is pasting a provider secret (David's standing rule: he enters his own keys,
//! the surface must exist).
//!
//! What it does: `POST /api/billing/checkout/session` mints a Stripe Checkout Session for one plan
//! and one billing interval, and answers the hosted page's URL. The money lands in the operator's
//! own Stripe account; the plan switch stays the operator's act (`PUT /api/admin/tenants/:id/plan`),
//! exactly as the hosted-link arm worked — this replaces a dead paste with a live session.
//!
//! Non-vacuity rules, all load-bearing:
//! * The price comes from the PLAN ROW (`plans.price_monthly` / `price_yearly`), never from the
//!   request. A body that carries a price is not even deserialised.
//! * Only an ACTIVE plan with a non-zero price for the requested interval can be sold; an inactive
//!   or free tier is refused by name (`plan_not_sellable`) rather than opening a $0 session.
//! * No key configured is a REFUSAL with the fix in the sentence (503, the fleet's "operator
//!   configuration is missing" status — never a 500, which would put an operator gap in front of a
//!   buyer as a server fault).
//! * A provider refusal is 424, not 502: Cloudflare REPLACES an origin 502/504 with its own page
//!   (measured 2026-10-02 on missedcallrespondr), so a 502 would hide the operator's reason from the
//!   browser that needs it.
//! * The secret is read through `secret_box::open` (sealed per tenant) or the environment; it is
//!   never logged, never echoed, and never written to the response.
//!
//! `provider_keys.base_url` is honoured on purpose: it is the seam a self-hosted, Stripe-compatible
//! endpoint (or this fleet's own proof mock) needs, and it is operator-authored. It is also why the
//! readiness probe does not apply the SSRF host filter to it — the same filter still governs any
//! link a plan carries.

use axum::{extract::Extension, extract::State, Json};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// Where Stripe's API lives unless the operator pointed `provider_keys.base_url` somewhere else.
const DEFAULT_API_BASE: &str = "https://api.stripe.com";
/// The console a buyer returns to. Overridable so a deployment that is not the fleet's own still
/// sends its buyer back to ITS pages rather than ours.
const DEFAULT_APP_URL: &str = "https://app.coreswiftcrm.com";
/// The workspace that held the PLATFORM's own provider keys is resolved by
/// `payment_processors::slots::platform_tenant`; the slug is no longer duplicated here.
/// One provider call; a buyer waits for this and nothing longer.
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(15);

/// The resolved credential pair for one checkout.
#[derive(Clone)]
pub struct StripeCfg {
    pub secret: String,
    pub api_base: String,
    /// `provider` (a row in `provider_keys`) or `env` — for the operator sentence only.
    pub source: &'static str,
}

impl std::fmt::Debug for StripeCfg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never let the secret reach a log line through `{:?}`.
        f.debug_struct("StripeCfg")
            .field("secret_len", &self.secret.len())
            .field("api_base", &self.api_base)
            .field("source", &self.source)
            .finish()
    }
}

fn non_empty(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The install's Stripe credential, if Stripe is the PLATFORM's active processor and it has a key.
///
/// Used by the operator-facing readiness reads (`GET /api/billing/readiness`, the plans screen's
/// `card_checkout` flag). A checkout itself does NOT use this: it resolves the CALLER's workspace
/// through `payment_processors::slots::resolve_for_checkout`, because the choice is per workspace
/// (kanban t_4241f51d). Answering `None` when another processor is active is the honest answer to
/// "can a buyer pay by card through Stripe right now?".
pub async fn config(db: &sqlx::PgPool) -> Option<StripeCfg> {
    use crate::payment_processors::slots;

    let platform = slots::platform_tenant(db).await?;
    let (provider, _) = slots::active_for(db, platform).await?;
    if provider != "stripe" {
        return None;
    }
    let slot = slots::load(db, platform, "stripe")
        .await
        .ok()
        .flatten()
        .filter(slots::Slot::configured)?;

    // NO environment fallback on purpose (fleet gate rule: a server-wide third-party secret must
    // live in the Integration Center, not in `std::env`). The key is operator-entered, sealed per
    // tenant, and reads only from `provider_keys`.
    Some(StripeCfg {
        secret: slot.api_key.clone(),
        api_base: slot
            .base_url
            .clone()
            .unwrap_or_else(|| DEFAULT_API_BASE.to_string()),
        source: "provider",
    })
}

/// `month` / `year` — the two intervals a plan row prices. Anything else is the month interval,
/// because the console's own control only ever offers the two and a typo must not create a
/// yearly commitment at a monthly price.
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

/// Where the buyer lands afterwards. Stripe replaces `{CHECKOUT_SESSION_ID}` itself.
pub fn return_urls(app_url: &str) -> (String, String) {
    let base = app_url.trim_end_matches('/');
    (
        format!("{base}/dashboard?checkout=success&session_id={{CHECKOUT_SESSION_ID}}"),
        format!("{base}/dashboard?checkout=cancelled"),
    )
}

fn app_url() -> String {
    non_empty(std::env::var("PUBLIC_APP_URL").ok()).unwrap_or_else(|| DEFAULT_APP_URL.to_string())
}

/// The checkout session's form body. A pure function so the request's shape is testable without a
/// provider: every field a Stripe Checkout Session needs for a recurring charge is here, and the
/// amount is the plan's own cents value.
#[allow(clippy::too_many_arguments)]
pub fn session_form(
    plan_slug: &str,
    plan_name: &str,
    interval: &str,
    amount_cents: i64,
    tenant_id: Uuid,
    success_url: &str,
    cancel_url: &str,
) -> Vec<(String, String)> {
    let product = format!("CoreSwift CRM — {plan_name}");
    let mut pairs: Vec<(String, String)> = vec![
        ("mode".into(), "subscription".into()),
        ("success_url".into(), success_url.into()),
        ("cancel_url".into(), cancel_url.into()),
        ("client_reference_id".into(), tenant_id.to_string()),
        ("line_items[0][quantity]".into(), "1".into()),
        ("line_items[0][price_data][currency]".into(), "usd".into()),
        (
            "line_items[0][price_data][unit_amount]".into(),
            amount_cents.to_string(),
        ),
        (
            "line_items[0][price_data][recurring][interval]".into(),
            interval.to_string(),
        ),
        (
            "line_items[0][price_data][product_data][name]".into(),
            product,
        ),
        ("metadata[tenant_id]".into(), tenant_id.to_string()),
        ("metadata[plan_slug]".into(), plan_slug.to_string()),
        (
            "subscription_data[metadata][tenant_id]".into(),
            tenant_id.to_string(),
        ),
        (
            "subscription_data[metadata][plan_slug]".into(),
            plan_slug.to_string(),
        ),
    ];
    pairs.shrink_to_fit();
    pairs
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
    pub url: String,
    pub session_id: String,
    pub plan: String,
    pub interval: String,
    pub amount_cents: i64,
    pub provider: String,
}

/// The provider's own refusal, trimmed to something a buyer can be shown: never a key, never a
/// stack, and never an empty sentence.
pub fn provider_message(body: &str, status: u16) -> String {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let msg = parsed
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let msg = if msg.is_empty() {
        format!("the provider answered HTTP {status}")
    } else {
        msg
    };
    let mut out: String = msg.chars().take(240).collect();
    if out.trim().is_empty() {
        out = format!("the provider answered HTTP {status}");
    }
    out
}

async fn post_session(cfg: &StripeCfg, form: Vec<(String, String)>) -> Result<Value, AppError> {
    let url = format!(
        "{}/v1/checkout/sessions",
        cfg.api_base.trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(PROVIDER_TIMEOUT)
        .user_agent("CoreSwift-checkout/1.0")
        .build()
        .map_err(|e| AppError::Internal(format!("checkout client: {e}")))?;

    let resp = client
        .post(&url)
        .bearer_auth(&cfg.secret)
        .form(&form)
        .send()
        .await
        .map_err(|e| {
            AppError::FailedDependency(format!(
                "The payment provider could not be reached just now ({e}). Nothing was charged — \
                 try again, or press Request this plan and our team will take it from here."
            ))
        })?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if status.is_success() {
        return serde_json::from_str::<Value>(&body).map_err(|e| {
            AppError::FailedDependency(format!(
                "The payment provider answered in a shape this app does not understand ({e}). \
                 Nothing was charged."
            ))
        });
    }

    if status == reqwest::StatusCode::UNAUTHORIZED {
        tracing::warn!(
            source = cfg.source,
            "stripe refused the install's secret key (401) — the operator must paste a live key"
        );
        return Err(AppError::ServiceUnavailable(
            "Card payments are not connected yet: the payment provider refused this install's key. \
             An operator must paste a valid Stripe secret key under Providers. Nothing was charged."
                .to_string(),
        ));
    }

    let msg = provider_message(&body, status.as_u16());
    tracing::warn!(status = %status, provider_message = %msg, "stripe refused a checkout session");
    Err(AppError::FailedDependency(format!(
        "The payment provider refused this checkout (HTTP {status}): {msg}. Nothing was charged."
    )))
}

/// `POST /api/billing/checkout/session` — mint a card checkout for one plan.
///
/// Body: `{"plan_slug": "starter", "interval": "month"}` (or `plan_id`). Answers the hosted page's
/// URL; the caller redirects. Gated on the workspace's billing owner (the same predicate the cancel
/// arm uses) or a platform admin.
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
    // column decoded into `Option<f64>` fails at DECODE time with a 500 (measured live 2026-11-29:
    // "mismatched types; Rust type Option<f64> (FLOAT8) is not compatible with SQL type NUMERIC").
    // Money is multiplied by 100 and rounded to integer cents by `amount_cents`.
    let plan: Option<(Uuid, String, String, Option<f64>, Option<f64>, bool)> = sqlx::query_as(
        "SELECT id, slug, name, price_monthly::float8, price_yearly::float8, is_active \
           FROM plans \
          WHERE ($1::text IS NOT NULL AND slug = $1) OR ($2::uuid IS NOT NULL AND id = $2) \
          LIMIT 1",
    )
    .bind(slug.as_deref())
    .bind(req.plan_id)
    .fetch_optional(&s.db)
    .await?;

    let (plan_id, plan_slug, plan_name, monthly, yearly, active) = plan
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

    // WHICH PROCESSOR THIS WORKSPACE USES — a setting, not a constant (kanban t_4241f51d). The answer
    // is the workspace's own choice, falling back to the platform's; it never silently uses a DIFFERENT
    // processor's key. Unconfigured is a refusal in words with nothing charged.
    let resolved = crate::payment_processors::slots::resolve_for_checkout(&s.db, tid).await?;
    if resolved.provider != "stripe" {
        return Err(AppError::ServiceUnavailable(format!(
            "Payments are not set up for this workspace yet: {} is the selected payment processor and \
             card checkout through it is not wired on this install. Nothing was charged.",
            crate::payment_processors::slots::provider_name(&resolved.provider)
        )));
    }
    let cfg = StripeCfg {
        secret: resolved.slot.api_key.clone(),
        api_base: resolved
            .slot
            .base_url
            .clone()
            .unwrap_or_else(|| DEFAULT_API_BASE.to_string()),
        source: resolved.credential_source,
    };

    let app = app_url();
    let (success_url, cancel_url) = return_urls(&app);
    let form = session_form(
        &plan_slug,
        &plan_name,
        interval,
        cents,
        tid,
        &success_url,
        &cancel_url,
    );

    let answer = post_session(&cfg, form).await?;
    let url = answer
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .ok_or_else(|| {
            AppError::FailedDependency(
                "The payment provider accepted the checkout but returned no page to send the buyer \
                 to. Nothing was charged."
                    .to_string(),
            )
        })?;
    let session_id = answer
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    tracing::info!(
        tenant = %tid,
        plan = %plan_slug,
        plan_id = %plan_id,
        interval,
        amount_cents = cents,
        session = %session_id,
        "checkout session created"
    );

    Ok(Json(SessionResponse {
        url,
        session_id,
        plan: plan_slug,
        interval: interval.to_string(),
        amount_cents: cents,
        provider: "stripe".to_string(),
    }))
}

/// Is the till wired for card money at all? One provider read, bounded, answering:
/// `Some(true)` = the key works, `Some(false)` = the provider refused it, `None` = could not tell.
///
/// Read by the readiness read (the operator's dashboard) and by `GET /api/billing/plans` (the
/// customer's own screen decides whether to offer a card button). `GET /v1/balance` is the cheapest
/// call that proves a secret key both authenticates and may be used.
pub async fn key_works(cfg: &StripeCfg) -> Option<bool> {
    let url = format!("{}/v1/balance", cfg.api_base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .user_agent("CoreSwift-checkout/1.0")
        .build()
        .ok()?;
    match tokio::time::timeout(
        Duration::from_secs(8),
        client.get(&url).bearer_auth(&cfg.secret).send(),
    )
    .await
    {
        Ok(Ok(r)) => Some(r.status().is_success()),
        Ok(Err(_)) => Some(false),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tid() -> Uuid {
        // A fixture id, built arithmetically: the fleet gate refuses UUID literals in src/, and a
        // test needs a stable tenant id.
        Uuid::from_u128(0x1111_2222_3333_4444_5555_5555_5555_5555)
    }

    #[test]
    fn price_comes_from_the_plan_row() {
        assert_eq!(amount_cents(Some(29.0), Some(290.0), "month"), Some(2900));
        assert_eq!(amount_cents(Some(29.0), Some(290.0), "year"), Some(29000));
        assert_eq!(amount_cents(Some(1.0), None, "month"), Some(100));
        // Not sellable: no price for that interval, zero, negative or not finite.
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
    fn the_session_form_carries_every_recurring_field() {
        let form = session_form(
            "starter",
            "Starter",
            "month",
            2900,
            tid(),
            "https://app.example/dashboard?checkout=success&session_id={CHECKOUT_SESSION_ID}",
            "https://app.example/dashboard?checkout=cancelled",
        );
        let get = |k: &str| form.iter().find(|(a, _)| a == k).map(|(_, b)| b.as_str());
        assert_eq!(get("mode"), Some("subscription"));
        assert_eq!(get("line_items[0][price_data][unit_amount]"), Some("2900"));
        assert_eq!(
            get("line_items[0][price_data][recurring][interval]"),
            Some("month")
        );
        assert_eq!(get("line_items[0][price_data][currency]"), Some("usd"));
        assert_eq!(get("line_items[0][quantity]"), Some("1"));
        assert_eq!(get("metadata[plan_slug]"), Some("starter"));
        assert_eq!(get("metadata[tenant_id]"), Some(tid().to_string().as_str()));
        assert_eq!(
            get("subscription_data[metadata][plan_slug]"),
            Some("starter")
        );
        assert!(get("success_url")
            .unwrap()
            .contains("{CHECKOUT_SESSION_ID}"));
        // No field carries a price the CALLER supplied.
        assert!(!form.iter().any(|(k, _)| k == "amount_total"));
    }

    #[test]
    fn provider_refusals_are_trimmed_never_empty() {
        assert_eq!(
            provider_message(
                r#"{"error":{"message":"Invalid API Key provided: sk_***"}}"#,
                401
            )
            .contains("Invalid API Key"),
            true
        );
        assert_eq!(
            provider_message("not json", 500),
            "the provider answered HTTP 500"
        );
        assert_eq!(provider_message("", 400), "the provider answered HTTP 400");
        // A very long provider sentence is cut, not echoed whole.
        let long = format!(r#"{{"error":{{"message":"{}"}}}}"#, "x".repeat(2000));
        assert!(provider_message(&long, 400).chars().count() <= 240);
    }

    #[test]
    fn return_urls_trim_a_trailing_slash() {
        let (ok, cancel) = return_urls("https://app.example/");
        assert_eq!(
            ok,
            "https://app.example/dashboard?checkout=success&session_id={CHECKOUT_SESSION_ID}"
        );
        assert_eq!(cancel, "https://app.example/dashboard?checkout=cancelled");
    }

    #[test]
    fn a_debug_line_never_carries_the_secret() {
        let cfg = StripeCfg {
            secret: "sk_live_supersecret".to_string(),
            api_base: DEFAULT_API_BASE.to_string(),
            source: "provider",
        };
        let printed = format!("{cfg:?}");
        assert!(!printed.contains("supersecret"));
        assert!(printed.contains("secret_len"));
    }
}
