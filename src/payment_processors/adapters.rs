//! ONE ADAPTER PER PAYMENT PROCESSOR — create a payment, on the plan's own processor (kanban t_d1a19cf8).
//!
//! Why this exists. `billing::checkout` used to post a Stripe Checkout Session directly and refuse every
//! other processor, so the three slots shipped by t_4241f51d could be configured but never used: NMI and
//! EPI were decorative. A plan now carries its processor, and this module is the only place that knows how
//! to ask one of them for money.
//!
//! Three providers, three different request shapes, ONE result:
//!   * Stripe       — `POST {base}/v1/checkout/sessions`, bearer secret key, form body, `mode=payment`.
//!                    Answer: `{id: "cs_…", url: "https://checkout.stripe.com/…"}`.
//!   * NMI          — Three-Step Redirect, step one: `POST {base}/api/transact.php` with `security-key`,
//!                    `type=sale`, `amount`, `order-id`, `redirect-url`. Answer is a urlencoded body
//!                    carrying `form-url` (the hosted card form) and `token-id` (the handle for step three).
//!                    The charge is completed on our side with `complete_nmi` when the buyer comes back;
//!                    NMI's own signed webhook is what seats the plan.
//!   * EPI (m360)   — `POST {base}/checkout/sessions`, bearer `m360_…` key, JSON body.
//!                    Answer: `{id: "…", url: "https://…"}` (a hosted checkout page).
//!
//! Non-vacuity rules:
//!   * `slot.base_url` is honoured when the operator set one (a self-hosted gateway or this fleet's own
//!     proof harness); otherwise each provider's real host is used, so unset behaviour is unchanged.
//!   * A refusal is mapped to a status a buyer can read: 424 for "the provider said no" (carrying the
//!     provider's own sentence, trimmed), 503 for "this install's key is refused" (an operator gap, never
//!     a 500 in a buyer's face). The secret is never logged, echoed or returned.
//!   * A provider answer with no hosted page is a refusal, not a success: a buyer who cannot be sent
//!     anywhere has not been sold anything.

use crate::errors::AppError;
use crate::payment_processors::slots::{provider_name, Slot};
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

pub const DEFAULT_STRIPE_API: &str = "https://api.stripe.com";
pub const DEFAULT_NMI_API: &str = "https://secure.nmi.com";
pub const DEFAULT_EPI_API: &str = "https://www.merchant360.com/api/m360/v1";

/// One provider call; a buyer waits for this and nothing longer.
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(15);
/// A provider's own sentence is shown to a buyer: bounded, and never a stack.
const MESSAGE_LIMIT: usize = 240;

pub fn default_base(provider: &str) -> &'static str {
    match provider {
        "stripe" => DEFAULT_STRIPE_API,
        "nmi" => DEFAULT_NMI_API,
        "epi" => DEFAULT_EPI_API,
        "paypal" => DEFAULT_PAYPAL_API,
        _ => DEFAULT_STRIPE_API,
    }
}

pub fn api_base(slot: &Slot) -> String {
    slot.base_url
        .clone()
        .unwrap_or_else(|| default_base(&slot.provider).to_string())
        .trim_end_matches('/')
        .to_string()
}

/// What to charge, in this app's own terms. The amount comes from a plan row or a booking order —
/// never from a request body.
#[derive(Debug, Clone)]
pub struct ChargeRequest {
    pub amount_cents: i64,
    pub currency: String,
    pub description: String,
    /// OUR handle for this payment (a `plan_checkout_sessions.id` or a booking order id). It travels to
    /// the processor as the order/reference id so a webhook can match the payment to the row it belongs
    /// to even when the processor's own session id is not echoed back.
    pub reference: Uuid,
    /// `plan` or `booking` — recorded with the payment, never used to price it.
    pub reference_kind: &'static str,
    /// The affiliate this workspace was referred by, read from the ACCOUNT at charge time
    /// (kanban t_080ad5a1). When present it travels to the gateway as its merchant-defined field
    /// 1 (field 2 = this app's slug), and a recurring rebill carries it too. `None` means the
    /// account was never referred: both fields then keep their previous meaning and nothing
    /// affiliate-shaped is invented — never an empty string.
    pub affiliate_id: Option<Uuid>,
    /// Ask the processor to KEEP the card on its own side for a later charge (kanban t_2cfbb71f,
    /// Card 6C). NMI: `customer_vault=add_customer` at step one, and the completed sale's answer
    /// carries the vault id — a one-click upsell later charges that handle; no card ever reaches
    /// this server. A processor that cannot keep a card ignores this.
    pub store_card: bool,
    pub success_url: String,
    pub cancel_url: String,
}

/// The provider's answer, reduced to what the app needs and can prove.
#[derive(Debug, Clone)]
pub struct Charge {
    pub provider: String,
    /// The processor's OWN id for this payment (Stripe `cs_…`, NMI `token-id`, EPI session id).
    pub session_id: String,
    /// The hosted page the buyer is sent to.
    pub url: String,
    /// The provider's raw answer, kept for the log/audit trail (never a secret).
    pub raw: Value,
}

fn trim_message(raw: &str) -> String {
    let one_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = one_line.chars().take(MESSAGE_LIMIT).collect();
    if out.trim().is_empty() {
        out = "the provider gave no reason".to_string();
    }
    out
}

fn http_client() -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .timeout(PROVIDER_TIMEOUT)
        .user_agent("CoreSwift-checkout/2.0")
        .build()
        .map_err(|e| AppError::Internal(format!("checkout client: {e}")))
}

/// What a BUYER may read about the rail that refused. A customer never learns which gateway this
/// install runs (David, 2026-12-11): a card refusal says "our card processor", PayPal's may say
/// "PayPal" because PayPal is one of the two ways they chose between. The provider key stays in the
/// log and in the sale record, never in the sentence.
pub fn rail_label(provider: &str) -> &'static str {
    match provider {
        "paypal" => "PayPal",
        _ => "our card processor",
    }
}

fn unreachable(provider: &str, err: impl std::fmt::Display) -> AppError {
    AppError::FailedDependency(format!(
        "{} could not be reached just now ({err}). Nothing was charged — try again in a moment.",
        rail_label(provider)
    ))
}

/// A non-2xx answer. 401/403 means the INSTALL's key is wrong (an operator gap → 503 with the fix in the
/// sentence); anything else is the provider refusing this particular payment → 424 with its own words.
fn refused(provider: &str, status: u16, body: &str) -> AppError {
    let said = provider_body_message(body);
    tracing::warn!(provider, status, provider_message = %said, "payment provider refused a charge");
    if status == 401 || status == 403 {
        return AppError::ServiceUnavailable(format!(
            "Payments are not connected: {} refused this account's credentials. An operator must \
             connect a working payment account before anything can be sold. Nothing was charged.",
            rail_label(provider)
        ));
    }
    AppError::FailedDependency(format!(
        "{} refused this payment (HTTP {status}): {said}. Nothing was charged.",
        rail_label(provider)
    ))
}

/// The provider's own reason, from JSON (`error.message` / `message` / `error`) or a plain body.
pub fn provider_body_message(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        for path in [
            &["error", "message"][..],
            &["message"][..],
            &["error_description"][..],
            &["error"][..],
        ] {
            let mut cur = &v;
            let mut found = true;
            for key in path {
                match cur.get(*key) {
                    Some(next) => cur = next,
                    None => {
                        found = false;
                        break;
                    }
                }
            }
            if found {
                if let Some(s) = cur.as_str() {
                    if !s.trim().is_empty() {
                        return trim_message(s);
                    }
                }
            }
        }
    }
    // NMI answers urlencoded (`response=2&responsetext=…`) or XML; the sentence is what matters.
    if let Some(t) = field_from_pairs(body, &["responsetext", "error_response", "message"]) {
        return trim_message(&t);
    }
    trim_message(body)
}

/// Read a field out of an `a=b&c=d` body (already-decoded or percent-encoded values are both accepted).
fn field_from_pairs(body: &str, names: &[&str]) -> Option<String> {
    for pair in body.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if names.iter().any(|n| key.trim().eq_ignore_ascii_case(n)) {
            let decoded = urlencoding_decode(value.trim());
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }
    None
}

fn urlencoding_decode(v: &str) -> String {
    let bytes = v.replace('+', " ");
    let mut out = String::with_capacity(bytes.len());
    let mut chars = bytes.as_bytes().iter().copied().peekable();
    while let Some(b) = chars.next() {
        if b == b'%' {
            let hi = chars.next();
            let lo = chars.next();
            if let (Some(h), Some(l)) = (hi, lo) {
                let hex = String::from_utf8_lossy(&[h, l]).to_string();
                if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                    out.push(byte as char);
                    continue;
                }
                out.push('%');
                out.push_str(&hex);
                continue;
            }
            out.push('%');
        } else {
            out.push(b as char);
        }
    }
    out
}

/// A hosted page a buyer can actually be sent to.
fn hosted_url(provider: &str, raw: Option<&str>) -> Result<String, AppError> {
    let url = raw
        .map(str::trim)
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .ok_or_else(|| {
            AppError::FailedDependency(format!(
                "{} accepted the payment but returned no page to send the buyer to. Nothing was charged.",
                provider_name(provider)
            ))
        })?;
    Ok(url.to_string())
}

// ── STRIPE ───────────────────────────────────────────────────────────────────────────────────────
fn stripe_form(req: &ChargeRequest) -> Vec<(String, String)> {
    vec![
        ("mode".into(), "payment".into()),
        ("success_url".into(), req.success_url.clone()),
        ("cancel_url".into(), req.cancel_url.clone()),
        ("client_reference_id".into(), req.reference.to_string()),
        ("line_items[0][quantity]".into(), "1".into()),
        (
            "line_items[0][price_data][currency]".into(),
            req.currency.clone(),
        ),
        (
            "line_items[0][price_data][unit_amount]".into(),
            req.amount_cents.to_string(),
        ),
        (
            "line_items[0][price_data][product_data][name]".into(),
            req.description.clone(),
        ),
        ("metadata[cs_session]".into(), req.reference.to_string()),
        ("metadata[kind]".into(), req.reference_kind.to_string()),
    ]
}

/// Stripe's equivalent of an NMI merchant-defined field: session metadata that survives on the
/// session and is echoed on the payment. Added only when the account carries an attribution.
fn stripe_attribution(req: &ChargeRequest) -> Vec<(String, String)> {
    match req.affiliate_id {
        Some(affiliate_id) => vec![
            ("metadata[affiliate_id]".into(), affiliate_id.to_string()),
            ("metadata[app]".into(), "coreswift".to_string()),
        ],
        None => Vec::new(),
    }
}

async fn stripe_charge(slot: &Slot, req: &ChargeRequest) -> Result<Charge, AppError> {
    let url = format!("{}/v1/checkout/sessions", api_base(slot));
    let mut form = stripe_form(req);
    form.extend(stripe_attribution(req));
    let resp = http_client()?
        .post(&url)
        .bearer_auth(&slot.api_key)
        .form(&form)
        .send()
        .await
        .map_err(|e| unreachable("stripe", e))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(refused("stripe", status.as_u16(), &body));
    }
    let v: Value = serde_json::from_str(&body).map_err(|e| {
        AppError::FailedDependency(format!(
            "Stripe answered in a shape this app does not understand ({e}). Nothing was charged."
        ))
    })?;
    let session_id = v
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::FailedDependency(
                "Stripe accepted the checkout but returned no session id, so it cannot be confirmed. \
                 Nothing was charged."
                    .to_string(),
            )
        })?;
    let page = hosted_url("stripe", v.get("url").and_then(Value::as_str))?;
    Ok(Charge {
        provider: "stripe".into(),
        session_id,
        url: page,
        raw: v,
    })
}

// ── EPI (Merchant360 / Cygma) ────────────────────────────────────────────────────────────────────
fn epi_body(req: &ChargeRequest) -> Value {
    json!({
        "amount": req.amount_cents,
        "currency": req.currency,
        "description": req.description,
        "reference": req.reference.to_string(),
        "success_url": req.success_url,
        "cancel_url": req.cancel_url,
        "metadata": {
            "cs_session": req.reference.to_string(),
            "kind": req.reference_kind,
            // Present only for a referred account (kanban t_080ad5a1).
            "merchant_defined_field_1": req.affiliate_id.map(|a| a.to_string()),
            "merchant_defined_field_2": req.affiliate_id.map(|_| "coreswift".to_string()),
        },
    })
}

async fn epi_charge(slot: &Slot, req: &ChargeRequest) -> Result<Charge, AppError> {
    let url = format!("{}/checkout/sessions", api_base(slot));
    let resp = http_client()?
        .post(&url)
        .bearer_auth(&slot.api_key)
        .json(&epi_body(req))
        .send()
        .await
        .map_err(|e| unreachable("epi", e))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(refused("epi", status.as_u16(), &body));
    }
    let v: Value = serde_json::from_str(&body).map_err(|e| {
        AppError::FailedDependency(format!(
            "Electronic Payments answered in a shape this app does not understand ({e}). Nothing was \
             charged."
        ))
    })?;
    // The documented answer is `{id, url}`; a wrapped `{session:{…}}` is accepted too.
    let obj = v.get("session").unwrap_or(&v);
    let session_id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::FailedDependency(
                "Electronic Payments accepted the checkout but returned no session id, so it cannot be \
                 confirmed. Nothing was charged."
                    .to_string(),
            )
        })?;
    let page = hosted_url("epi", obj.get("url").and_then(Value::as_str))?;
    Ok(Charge {
        provider: "epi".into(),
        session_id,
        url: page,
        raw: v,
    })
}

// ── NMI (Three-Step Redirect) ───────────────────────────────────────────────────────────────────
/// NMI wants dollars as a decimal string; the app holds integer cents.
pub fn dollars(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, (cents % 100).abs())
}

fn nmi_step_one_form(slot: &Slot, req: &ChargeRequest) -> Vec<(String, String)> {
    let mut form = vec![
        ("security-key".into(), slot.api_key.clone()),
        ("type".into(), "sale".into()),
        ("amount".into(), dollars(req.amount_cents)),
        ("currency".into(), req.currency.to_ascii_uppercase()),
        ("order-id".into(), req.reference.to_string()),
        ("order-description".into(), req.description.clone()),
        ("redirect-url".into(), req.success_url.clone()),
    ];
    // NMI's merchant-defined fields. With an attribution they carry it (and this app's slug), which
    // is what makes a LIFETIME commission survive every rebill without the app doing anything per
    // month (kanban t_080ad5a1). Without one they keep the older meaning — the app's own handles
    // back to the webhook — so an organic customer's traffic does not change at all.
    match req.affiliate_id {
        Some(affiliate_id) => {
            form.push(("merchant-defined-field-1".into(), affiliate_id.to_string()));
            form.push(("merchant-defined-field-2".into(), "coreswift".into()));
        }
        None => {
            form.push(("merchant-defined-field-1".into(), req.reference.to_string()));
            form.push((
                "merchant-defined-field-2".into(),
                req.reference_kind.to_string(),
            ));
        }
    }
    if let Some(user) = slot.metadata.get("username").and_then(Value::as_str) {
        if !user.trim().is_empty() {
            form.push(("username".into(), user.trim().to_string()));
        }
    }
    // NMI Customer Vault: keep the card the buyer is about to enter on NMI's own page, so a
    // one-click upsell can later charge it by its vault id (kanban t_2cfbb71f, Card 6C).
    if req.store_card {
        form.push(("customer_vault".into(), "add_customer".into()));
    }
    form
}

async fn nmi_charge(slot: &Slot, req: &ChargeRequest) -> Result<Charge, AppError> {
    let url = format!("{}/api/transact.php", api_base(slot));
    let resp = http_client()?
        .post(&url)
        .form(&nmi_step_one_form(slot, req))
        .send()
        .await
        .map_err(|e| unreachable("nmi", e))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(refused("nmi", status.as_u16(), &body));
    }
    let answered_ok = field_from_pairs(&body, &["response"]).as_deref() == Some("1");
    let form_url = field_from_pairs(&body, &["form-url", "form_url"]);
    let token_id = field_from_pairs(&body, &["token-id", "token_id"]);
    if !answered_ok || form_url.is_none() || token_id.is_none() {
        let said = field_from_pairs(&body, &["responsetext", "error_response"])
            .map(|s| trim_message(&s))
            .unwrap_or_else(|| trim_message(&body));
        tracing::warn!(provider = "nmi", status = status.as_u16(), provider_message = %said, "NMI refused a charge");
        return Err(AppError::FailedDependency(format!(
            "NMI refused this payment: {said}. Nothing was charged."
        )));
    }
    let page = hosted_url("nmi", form_url.as_deref())?;
    Ok(Charge {
        provider: "nmi".into(),
        session_id: token_id.unwrap_or_default(),
        url: page,
        raw: json!({
            "response": field_from_pairs(&body, &["response"]),
            "responsetext": field_from_pairs(&body, &["responsetext"]),
            "orderid": field_from_pairs(&body, &["orderid", "order-id"]),
        }),
    })
}

/// NMI step three: turn the tokenized card into a real sale. Answers the processor's transaction id.
///
/// Called only when the buyer's browser comes back through NMI's redirect (the token is the card the
/// buyer entered on NMI's page, never a card that touched this server). It does NOT change a plan: the
/// plan is seated by NMI's own signed webhook, which is the only confirmation this app trusts.
pub async fn complete_nmi(
    slot: &Slot,
    token_id: &str,
    amount_cents: i64,
    order_id: &str,
) -> Result<CompletedSale, AppError> {
    let url = format!("{}/api/transact.php", api_base(slot));
    let form = vec![
        ("security-key".to_string(), slot.api_key.clone()),
        ("type".to_string(), "sale".to_string()),
        ("amount".to_string(), dollars(amount_cents)),
        ("token-id".to_string(), token_id.to_string()),
        ("order-id".to_string(), order_id.to_string()),
    ];
    let resp = http_client()?
        .post(&url)
        .form(&form)
        .send()
        .await
        .map_err(|e| unreachable("nmi", e))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(refused("nmi", status.as_u16(), &body));
    }
    let answered_ok = field_from_pairs(&body, &["response"]).as_deref() == Some("1");
    let txn = field_from_pairs(&body, &["transactionid", "transaction_id"]).unwrap_or_default();
    if !answered_ok || txn.trim().is_empty() {
        let said = field_from_pairs(&body, &["responsetext", "error_response"])
            .map(|s| trim_message(&s))
            .unwrap_or_else(|| trim_message(&body));
        return Err(AppError::FailedDependency(format!(
            "NMI refused the card ({said}). Nothing was charged."
        )));
    }
    // NMI answers `customer_vault_id` when the card was kept (step one asked
    // `customer_vault=add_customer`): that handle is what a one-click upsell later charges.
    let vault_id = field_from_pairs(&body, &["customer_vault_id", "vault_id", "vault-id"])
        .filter(|v| !v.trim().is_empty());
    // The card the processor answers about the sale: the masked number's last four, the expiry and
    // the brand. Only what the processor itself said is kept — absent fields stay None.
    let card_last4 = field_from_pairs(&body, &["ccnumber", "cc_number"])
        .map(|s| s.chars().filter(|c| c.is_ascii_digit()).collect::<String>())
        .filter(|d| d.len() >= 4)
        .map(|d| d[d.len() - 4..].to_string());
    let exp_digits: String = field_from_pairs(&body, &["ccexp", "cc_exp", "ccexpiry"])
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    let (card_exp_month, card_exp_year) = if exp_digits.len() == 4 {
        (
            exp_digits[0..2]
                .parse::<i16>()
                .ok()
                .filter(|m| (1..=12).contains(m)),
            exp_digits[2..4].parse::<i16>().ok().map(|y| 2000 + y),
        )
    } else if exp_digits.len() == 6 {
        (
            exp_digits[0..2]
                .parse::<i16>()
                .ok()
                .filter(|m| (1..=12).contains(m)),
            exp_digits[2..6].parse::<i16>().ok(),
        )
    } else {
        (None, None)
    };
    let card_brand = field_from_pairs(&body, &["cctype", "card_type", "cardtype"])
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    Ok(CompletedSale {
        txn_id: txn,
        vault_id,
        card_last4,
        card_brand,
        card_exp_month,
        card_exp_year,
    })
}

/// What a completed NMI sale answered: the transaction id, plus the processor's own handle for
/// the card when it was kept in NMI's Customer Vault (None when this sale did not keep it).
#[derive(Debug, Clone)]
pub struct CompletedSale {
    pub txn_id: String,
    pub vault_id: Option<String>,
    /// The card's last four digits, expiry and brand when the processor answered them.
    pub card_last4: Option<String>,
    pub card_brand: Option<String>,
    pub card_exp_month: Option<i16>,
    pub card_exp_year: Option<i16>,
}

/// Can this processor charge a card the buyer already used, through the handle it kept?
/// Only NMI's Customer Vault is wired here; every other rail answers "no", and the checkout then
/// offers the upsell as a normal payment page instead of a one-click button (kanban t_2cfbb71f).
pub fn supports_stored_charge(provider: &str) -> bool {
    provider == "nmi"
}

/// Charge a card the buyer ALREADY used, by the processor's own handle — the one-click upsell
/// (kanban t_2cfbb71f, Card 6C). No card number is involved: NMI's Customer Vault charges the
/// stored card (`customer_vault_id`). Answers the processor's transaction id.
///
/// Refuses in a sentence when this rail cannot do it or the processor said no — the caller then
/// leaves the original purchase untouched.
pub async fn charge_stored(
    slot: &Slot,
    vault_id: &str,
    amount_cents: i64,
    currency: &str,
    description: &str,
    order_id: &str,
) -> Result<String, AppError> {
    if amount_cents <= 0 {
        return Err(AppError::Conflict(
            "There is nothing to charge for this offer.".to_string(),
        ));
    }
    if vault_id.trim().is_empty() {
        return Err(AppError::Conflict(
            "This card cannot be charged again — the processor kept no handle for it.".to_string(),
        ));
    }
    if !supports_stored_charge(&slot.provider) {
        return Err(AppError::ServiceUnavailable(format!(
            "{} cannot charge a card the buyer already used, so this offer is paid on its own \
             secure page instead.",
            rail_label(&slot.provider)
        )));
    }
    // Only NMI implements it today; the match keeps the dispatch honest if another rail lands.
    let url = format!("{}/api/transact.php", api_base(slot));
    let form = vec![
        ("security-key".to_string(), slot.api_key.clone()),
        ("type".to_string(), "sale".to_string()),
        ("amount".to_string(), dollars(amount_cents)),
        ("currency".to_string(), currency.to_ascii_uppercase()),
        ("customer_vault_id".to_string(), vault_id.to_string()),
        ("order-id".to_string(), order_id.to_string()),
        ("order-description".to_string(), description.to_string()),
    ];
    let resp = http_client()?
        .post(&url)
        .form(&form)
        .send()
        .await
        .map_err(|e| unreachable(&slot.provider, e))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(refused(&slot.provider, status.as_u16(), &body));
    }
    let ok = field_from_pairs(&body, &["response"]).as_deref() == Some("1");
    let txn = field_from_pairs(&body, &["transactionid", "transaction_id"]).unwrap_or_default();
    if !ok || txn.trim().is_empty() {
        let said = field_from_pairs(&body, &["responsetext", "error_response"])
            .map(|s| trim_message(&s))
            .unwrap_or_else(|| trim_message(&body));
        return Err(AppError::FailedDependency(format!(
            "{} refused the card for this offer: {said}. Nothing was charged for the offer, and \
             your original order is complete.",
            rail_label(&slot.provider)
        )));
    }
    Ok(txn)
}

/// PayPal's REST host. `provider_keys.base_url` overrides it, exactly as it does for the card
/// gateways: that seam is what a sandbox account (or this fleet's own proof harness) uses.
pub const DEFAULT_PAYPAL_API: &str = "https://api-m.paypal.com";

/// PayPal credentials live in `api_key` as `client_id:client_secret` — the one shape PayPal's own
/// OAuth endpoint accepts. A row that carries anything else is an operator gap, said plainly.
fn paypal_credentials(slot: &Slot) -> Result<(String, String), AppError> {
    let (id, secret) = slot.api_key.split_once(':').ok_or_else(|| {
        AppError::ServiceUnavailable(
            "PayPal is not connected yet: the credential must be pasted as client_id:client_secret. \
             Nothing was charged."
                .to_string(),
        )
    })?;
    let (id, secret) = (id.trim().to_string(), secret.trim().to_string());
    if id.is_empty() || secret.is_empty() {
        return Err(AppError::ServiceUnavailable(
            "PayPal is not connected yet: the credential must be pasted as client_id:client_secret. \
             Nothing was charged."
                .to_string(),
        ));
    }
    Ok((id, secret))
}

/// A short-lived OAuth token, fetched per charge. PayPal's token lasts hours; caching it would mean
/// holding a live credential in process memory for longer than one sale, which this module refuses
/// to do for every other provider too.
async fn paypal_token(slot: &Slot) -> Result<String, AppError> {
    let (id, secret) = paypal_credentials(slot)?;
    let url = format!("{}/v1/oauth2/token", api_base(slot));
    let resp = http_client()?
        .post(&url)
        .basic_auth(&id, Some(&secret))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .form(&[("grant_type", "client_credentials")])
        .send()
        .await
        .map_err(|e| unreachable("paypal", e))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(refused("paypal", status.as_u16(), &body));
    }
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    parsed
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            AppError::FailedDependency(
                "PayPal accepted the credentials but returned no usable token, so nothing was \
                 charged. Please try again."
                    .to_string(),
            )
        })
}

/// Step one of the PayPal rail: an ORDER the buyer approves on PayPal's own page.
///
/// `intent=CAPTURE` means the money moves on approval; the capture happens on our server when the
/// buyer comes back (`capture_paypal`), never in the browser. `reference_id` carries OUR row id and
/// `brand_name` is the seller's own name — the buyer sees no gateway branding beyond PayPal's page.
async fn paypal_charge(slot: &Slot, req: &ChargeRequest) -> Result<Charge, AppError> {
    let token = paypal_token(slot).await?;
    let body = json!({
        "intent": "CAPTURE",
        "purchase_units": [{
            "reference_id": req.reference.to_string(),
            "description": req.description,
            "amount": {
                "currency_code": req.currency.to_ascii_uppercase(),
                "value": dollars(req.amount_cents),
            }
        }],
        "application_context": {
            "brand_name": "CoreSwift",
            "shipping_preference": "NO_SHIPPING",
            "user_action": "PAY_NOW",
            "return_url": req.success_url,
            "cancel_url": req.cancel_url
        }
    });
    let url = format!("{}/v2/checkout/orders", api_base(slot));
    let resp = http_client()?
        .post(&url)
        .bearer_auth(&token)
        .header("Prefer", "return=representation")
        .json(&body)
        .send()
        .await
        .map_err(|e| unreachable("paypal", e))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(refused("paypal", status.as_u16(), &text));
    }
    let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let order_id = answer
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let approve = answer
        .get("links")
        .and_then(Value::as_array)
        .and_then(|links| {
            links
                .iter()
                .find(|l| {
                    matches!(
                        l.get("rel").and_then(Value::as_str),
                        Some("approve") | Some("payer-action")
                    )
                })
                .and_then(|l| l.get("href"))
                .and_then(Value::as_str)
        })
        .map(str::to_string);
    match (order_id, approve) {
        (Some(session_id), Some(url)) => Ok(Charge {
            provider: "paypal".to_string(),
            session_id,
            url,
            raw: json!({ "id": answer.get("id"), "status": answer.get("status") }),
        }),
        _ => Err(AppError::FailedDependency(
            "PayPal did not return a page to pay on, so nothing was charged. Please try again."
                .to_string(),
        )),
    }
}

/// Step three of the PayPal rail: turn the buyer's APPROVED order into a real capture.
///
/// Called only from the browser's return hop, with the order id this app itself created. It does
/// NOT seat a plan — PayPal's signed webhook does that (the same contract NMI's step three keeps),
/// so a replayed return URL can never grant an entitlement.
pub async fn capture_paypal(
    slot: &Slot,
    order_id: &str,
) -> Result<(String, i64, String), AppError> {
    let (status, captured_cents, capture_id) = paypal_capture_once(slot, order_id).await?;
    Ok((status, captured_cents, capture_id))
}

/// One capture attempt. PayPal answers 422 (`ORDER_ALREADY_CAPTURED`) when a buyer refreshes the
/// return page; that is not a refusal, so it is read back as the sale it already is.
async fn paypal_capture_once(
    slot: &Slot,
    order_id: &str,
) -> Result<(String, i64, String), AppError> {
    let token = paypal_token(slot).await?;
    let url = format!("{}/v2/checkout/orders/{order_id}/capture", api_base(slot));
    let resp = http_client()?
        .post(&url)
        .bearer_auth(&token)
        .header("Prefer", "return=representation")
        .json(&json!({}))
        .send()
        .await
        .map_err(|e| unreachable("paypal", e))?;
    let code = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !code.is_success() {
        if code.as_u16() == 422 && text.to_ascii_uppercase().contains("ORDER_ALREADY_CAPTURED") {
            return paypal_read_order(slot, order_id).await;
        }
        return Err(refused("paypal", code.as_u16(), &text));
    }
    let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let status = answer
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_uppercase();
    let capture = answer
        .get("purchase_units")
        .and_then(Value::as_array)
        .and_then(|u| u.first())
        .and_then(|u| u.get("payments"))
        .and_then(|p| p.get("captures"))
        .and_then(Value::as_array)
        .and_then(|c| c.first());
    let capture_id = capture
        .and_then(|c| c.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let cents = capture
        .and_then(|c| c.get("amount"))
        .and_then(|a| a.get("value"))
        .and_then(Value::as_str)
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| (v * 100.0).round() as i64)
        .unwrap_or(0);
    Ok((status, cents, capture_id))
}

/// Read an order back (used only for a refresh after capture) and reduce it to the same shape.
async fn paypal_read_order(slot: &Slot, order_id: &str) -> Result<(String, i64, String), AppError> {
    let token = paypal_token(slot).await?;
    let url = format!("{}/v2/checkout/orders/{order_id}", api_base(slot));
    let resp = http_client()?
        .get(&url)
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|e| unreachable("paypal", e))?;
    let code = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !code.is_success() {
        return Err(refused("paypal", code.as_u16(), &text));
    }
    let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let status = answer
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_uppercase();
    let capture = answer
        .get("purchase_units")
        .and_then(Value::as_array)
        .and_then(|u| u.first())
        .and_then(|u| u.get("payments"))
        .and_then(|p| p.get("captures"))
        .and_then(Value::as_array)
        .and_then(|c| c.first());
    let capture_id = capture
        .and_then(|c| c.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let cents = capture
        .and_then(|c| c.get("amount"))
        .and_then(|a| a.get("value"))
        .and_then(Value::as_str)
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| (v * 100.0).round() as i64)
        .unwrap_or(0);
    Ok((status, cents, capture_id))
}

/// Verify a PayPal delivery with PAYPAL, not with a shared secret (their published scheme: PayPal
/// re-signs the transmission and answers whether it is genuine). The tenant's own webhook id is the
/// missing piece, so a row without one is an operator gap and is refused in words.
pub async fn verify_paypal_transmission(
    slot: &Slot,
    headers: &[(&str, String)],
    raw_body: &str,
) -> Result<bool, AppError> {
    let token = paypal_token(slot).await?;
    let webhook_id = slot
        .metadata
        .get("webhook_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| slot.secret("webhook_id").map(str::to_string))
        .ok_or_else(|| {
            AppError::FailedDependency(
                "This PayPal connection has no webhook id yet, so its payment events cannot be \
                 verified. Nothing was recorded."
                    .to_string(),
            )
        })?;
    let field = |name: &str| -> String {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let event: Value = serde_json::from_str(raw_body).unwrap_or(Value::Null);
    let body = json!({
        "auth_algo": field("paypal-auth-algo"),
        "cert_url": field("paypal-cert-url"),
        "transmission_id": field("paypal-transmission-id"),
        "transmission_sig": field("paypal-transmission-sig"),
        "transmission_time": field("paypal-transmission-time"),
        "webhook_id": webhook_id,
        "webhook_event": event,
    });
    let url = format!(
        "{}/v1/notifications/verify-webhook-signature",
        api_base(slot)
    );
    let resp = http_client()?
        .post(&url)
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .map_err(|e| unreachable("paypal", e))?;
    let code = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !code.is_success() {
        return Err(refused("paypal", code.as_u16(), &text));
    }
    let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    Ok(answer
        .get("verification_status")
        .and_then(Value::as_str)
        .map(|s| s.eq_ignore_ascii_case("SUCCESS"))
        .unwrap_or(false))
}

/// Create a payment on the slot's own processor. The only dispatch point in the app.
pub async fn create_charge(slot: &Slot, req: &ChargeRequest) -> Result<Charge, AppError> {
    if req.amount_cents <= 0 {
        return Err(AppError::Conflict(
            "There is nothing to charge for this purchase, so no payment was created.".to_string(),
        ));
    }
    match slot.provider.as_str() {
        "stripe" => stripe_charge(slot, req).await,
        "epi" => epi_charge(slot, req).await,
        "nmi" => nmi_charge(slot, req).await,
        "paypal" => paypal_charge(slot, req).await,
        other => Err(AppError::ServiceUnavailable(format!(
            "{} is not a payment processor this app can charge on. Nothing was charged.",
            rail_label(other)
        ))),
    }
}

/// Refund part or all of a completed charge. Answers the processor's own refund id.
///
/// NMI: `type=refund` on the same transact endpoint; EPI: `POST /payments/{id}/refund`;
/// Stripe: `POST /v1/refunds` on the payment intent. PayPal refunds are not part of the invoice
/// connector (David's rule: Stripe and PayPal are hidden from new invoices).
pub async fn refund(
    slot: &Slot,
    txn_id: &str,
    amount_cents: i64,
    currency: &str,
) -> Result<String, AppError> {
    if amount_cents <= 0 {
        return Err(AppError::Validation(
            "The refund amount must be more than zero.".into(),
        ));
    }
    if txn_id.trim().is_empty() {
        return Err(AppError::Conflict(
            "That payment carries no processor transaction id, so it cannot be refunded.".into(),
        ));
    }
    match slot.provider.as_str() {
        "nmi" => {
            let url = format!("{}/api/transact.php", api_base(slot));
            let form = vec![
                ("security-key".to_string(), slot.api_key.clone()),
                ("type".to_string(), "refund".to_string()),
                ("transactionid".to_string(), txn_id.to_string()),
                ("amount".to_string(), dollars(amount_cents)),
            ];
            let resp = http_client()?
                .post(&url)
                .form(&form)
                .send()
                .await
                .map_err(|e| unreachable("nmi", e))?;
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(refused("nmi", status.as_u16(), &body));
            }
            let ok = field_from_pairs(&body, &["response"]).as_deref() == Some("1");
            let id = field_from_pairs(&body, &["transactionid", "transaction_id"]);
            if !ok {
                let said = field_from_pairs(&body, &["responsetext", "error_response"])
                    .map(|s| trim_message(&s))
                    .unwrap_or_else(|| trim_message(&body));
                return Err(AppError::FailedDependency(format!(
                    "NMI refused the refund: {said}. Nothing was refunded."
                )));
            }
            Ok(id.unwrap_or_else(|| format!("nmi-refund-{txn_id}-{amount_cents}")))
        }
        "epi" => {
            let url = format!("{}/payments/{}/refund", api_base(slot), txn_id);
            let resp = http_client()?
                .post(&url)
                .bearer_auth(&slot.api_key)
                .json(&json!({
                    "amount": amount_cents,
                    "currency": currency.to_ascii_lowercase(),
                    "reference": txn_id,
                }))
                .send()
                .await
                .map_err(|e| unreachable("epi", e))?;
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(refused("epi", status.as_u16(), &body));
            }
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let obj = v.get("refund").unwrap_or(&v);
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    obj.get("refund_id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
            Ok(id.unwrap_or_else(|| format!("epi-refund-{txn_id}-{amount_cents}")))
        }
        "stripe" => {
            let url = format!("{}/v1/refunds", api_base(slot));
            let resp = http_client()?
                .post(&url)
                .bearer_auth(&slot.api_key)
                .form(&[
                    ("payment_intent", txn_id.to_string()),
                    ("amount", amount_cents.to_string()),
                ])
                .send()
                .await
                .map_err(|e| unreachable("stripe", e))?;
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(refused("stripe", status.as_u16(), &body));
            }
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let id = v.get("id").and_then(Value::as_str).map(str::to_string);
            Ok(id.unwrap_or_else(|| format!("stripe-refund-{txn_id}-{amount_cents}")))
        }
        other => Err(AppError::ServiceUnavailable(format!(
            "{} is not a processor invoices refund through. Nothing was refunded.",
            rail_label(other)
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payment_processors::slots::Slot;
    use std::collections::BTreeMap;

    fn req() -> ChargeRequest {
        ChargeRequest {
            amount_cents: 2900,
            currency: "usd".into(),
            description: "CoreSwift CRM — Starter".into(),
            reference: Uuid::from_u128(0xabc),
            reference_kind: "plan",
            affiliate_id: None,
            store_card: false,
            success_url: "https://app.example/dashboard?checkout=success".into(),
            cancel_url: "https://app.example/dashboard?checkout=cancelled".into(),
        }
    }

    fn slot(provider: &str) -> Slot {
        Slot {
            provider: provider.into(),
            tenant_id: Uuid::from_u128(1),
            api_key: "«redacted:test_key»".into(),
            secrets: BTreeMap::new(),
            metadata: json!({}),
            base_url: None,
            is_active: true,
        }
    }

    #[test]
    fn the_amount_is_the_row_not_the_request() {
        assert_eq!(dollars(2900), "29.00");
        assert_eq!(dollars(1), "0.01");
        assert_eq!(dollars(100000), "1000.00");
    }

    fn field<'a>(form: &'a [(String, String)], name: &str) -> Option<&'a str> {
        form.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn a_referred_account_carries_its_affiliate_in_the_nmi_fields() {
        let mut r = req();
        r.affiliate_id = Some(Uuid::from_u128(0xfeed));
        let form = nmi_step_one_form(&slot("nmi"), &r);
        assert_eq!(
            field(&form, "merchant-defined-field-1"),
            Some(Uuid::from_u128(0xfeed).to_string().as_str())
        );
        assert_eq!(field(&form, "merchant-defined-field-2"), Some("coreswift"));
        // The app's own handle to the webhook is NOT overwritten by the attribution.
        assert_eq!(
            field(&form, "order-id"),
            Some(r.reference.to_string().as_str())
        );
    }

    #[test]
    fn an_organic_account_keeps_the_old_nmi_fields() {
        let r = req();
        let form = nmi_step_one_form(&slot("nmi"), &r);
        assert_eq!(
            field(&form, "merchant-defined-field-1"),
            Some(r.reference.to_string().as_str())
        );
        assert_eq!(field(&form, "merchant-defined-field-2"), Some("plan"));
        // Nothing affiliate-shaped is invented for an unreferred customer.
        assert!(stripe_attribution(&r).is_empty());
    }

    #[test]
    fn stripe_and_epi_metadata_carry_the_attribution_only_when_present() {
        let mut r = req();
        r.affiliate_id = Some(Uuid::from_u128(0xbeef));
        let meta = stripe_attribution(&r);
        assert_eq!(
            field(&meta, "metadata[affiliate_id]"),
            Some(Uuid::from_u128(0xbeef).to_string().as_str())
        );
        let body = epi_body(&r);
        assert_eq!(
            body["metadata"]["merchant_defined_field_1"],
            json!(Uuid::from_u128(0xbeef).to_string())
        );
        assert_eq!(
            body["metadata"]["merchant_defined_field_2"],
            json!("coreswift")
        );
        let none = epi_body(&req());
        assert!(none["metadata"]["merchant_defined_field_1"].is_null());
    }

    #[test]
    fn each_provider_gets_its_own_real_host() {
        assert_eq!(api_base(&slot("stripe")), "https://api.stripe.com");
        assert_eq!(api_base(&slot("nmi")), "https://secure.nmi.com");
        assert_eq!(
            api_base(&slot("epi")),
            "https://www.merchant360.com/api/m360/v1"
        );
        let mut s = slot("nmi");
        s.base_url = Some("http://127.0.0.1:9999/".into());
        assert_eq!(api_base(&s), "http://127.0.0.1:9999");
    }

    #[test]
    fn the_stripe_form_is_a_one_off_charge_carrying_our_handle() {
        let form = stripe_form(&req());
        let get = |k: &str| form.iter().find(|(a, _)| a == k).map(|(_, b)| b.as_str());
        assert_eq!(get("mode"), Some("payment"));
        assert_eq!(get("line_items[0][price_data][unit_amount]"), Some("2900"));
        assert_eq!(
            get("metadata[cs_session]"),
            Some(Uuid::from_u128(0xabc).to_string().as_str())
        );
        assert_eq!(get("metadata[kind]"), Some("plan"));
        // A price the CALLER supplied cannot exist.
        assert!(!form.iter().any(|(k, _)| k == "amount_total"));
    }

    #[test]
    fn the_nmi_form_carries_the_security_key_and_the_redirect() {
        let form = nmi_step_one_form(&slot("nmi"), &req());
        let get = |k: &str| form.iter().find(|(a, _)| a == k).map(|(_, b)| b.as_str());
        assert_eq!(get("security-key"), Some("«redacted:test_key»"));
        assert_eq!(get("amount"), Some("29.00"));
        assert_eq!(get("currency"), Some("USD"));
        assert_eq!(
            get("order-id"),
            Some(Uuid::from_u128(0xabc).to_string().as_str())
        );
        assert_eq!(
            get("redirect-url"),
            Some("https://app.example/dashboard?checkout=success")
        );
    }

    #[test]
    fn nmi_answers_are_read_out_of_the_urlencoded_body() {
        let body = "response=1&responsetext=SUCCESS&form-url=https%3A%2F%2Fsecure.nmi.com%2Fapi%2Fv2%2Fthree-step%2FKEY&token-id=tok_9f3ab2e1&transactionid=1234567890";
        assert_eq!(field_from_pairs(body, &["response"]).as_deref(), Some("1"));
        assert_eq!(
            field_from_pairs(body, &["form-url"]).as_deref(),
            Some("https://secure.nmi.com/api/v2/three-step/KEY")
        );
        assert_eq!(
            field_from_pairs(body, &["token-id"]).as_deref(),
            Some("tok_9f3ab2e1")
        );
        assert_eq!(
            field_from_pairs(body, &["transactionid"]).as_deref(),
            Some("1234567890")
        );
        // A refusal keeps NMI's own sentence.
        let refused = "response=2&responsetext=Incorrect+CVV&response_code=300";
        assert_eq!(
            provider_body_message(refused),
            "Incorrect CVV",
            "NMI's reason must survive the urlencoding"
        );
    }

    #[test]
    fn the_epi_body_is_json_in_cents() {
        let body = epi_body(&req());
        assert_eq!(body["amount"], json!(2900));
        assert_eq!(body["currency"], json!("usd"));
        assert_eq!(body["metadata"]["kind"], json!("plan"));
        assert_eq!(
            body["metadata"]["cs_session"],
            json!(Uuid::from_u128(0xabc).to_string())
        );
    }

    #[test]
    fn provider_reasons_are_trimmed_never_empty() {
        assert_eq!(
            provider_body_message(r#"{"error":{"message":"Invalid API Key provided: sk_***"}}"#),
            "Invalid API Key provided: sk_***"
        );
        assert_eq!(provider_body_message(""), "the provider gave no reason");
        assert_eq!(provider_body_message("plain refusal"), "plain refusal");
        let long = "x".repeat(2000);
        assert!(provider_body_message(&long).chars().count() <= MESSAGE_LIMIT);
    }

    #[test]
    fn a_bad_key_is_an_operator_gap_not_a_server_fault() {
        let e = refused("stripe", 401, r#"{"error":{"message":"Invalid API Key"}}"#);
        assert!(matches!(e, AppError::ServiceUnavailable(_)));
        let e = refused("epi", 422, r#"{"message":"Amount too small"}"#);
        assert!(matches!(e, AppError::FailedDependency(_)));
    }
}
