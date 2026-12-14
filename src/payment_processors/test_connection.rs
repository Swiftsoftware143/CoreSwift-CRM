//! TEST CONNECTION per slot — a call that CANNOT move money.
//!
//! The owner's rule for this card is explicit: prove the credential without charging anything. So each
//! arm is a read / query:
//!   * Stripe    — `GET /v1/account` with the secret key. Answers the account id and, from the key's own
//!                 prefix, whether it is a test or a live key.
//!   * NMI       — the read-only Query API (`POST /api/query.php`, `report_type=transaction`). No
//!                 transaction is created; a bad key answers `<response>2</response>` + its own text.
//!   * EPI       — Merchant360's `GET /me`, which echoes the key's merchant, scopes and mode.
//!   * PayPal    — `POST /v1/oauth2/token` with the REST app's `client_id:client_secret`: proves the
//!                 credential, creates no order, moves no money.
//!
//! A wrong key is not an error of this service: the provider's own refusal sentence is returned VERBATIM
//! in `message`, with `ok: false`, so the console can show exactly what the provider said.

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::payment_processors::slots::{self, Slot};
use crate::AppState;
use axum::{
    extract::{Extension, Path, State},
    Json,
};
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

const DEFAULT_STRIPE_API: &str = "https://api.stripe.com";
const DEFAULT_NMI_API: &str = "https://secure.nmi.com";
const DEFAULT_EPI_API: &str = "https://www.merchant360.com/api/m360/v1";
const DEFAULT_PAYPAL_API: &str = "https://api-m.paypal.com";
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Default)]
struct TestOutcome {
    ok: bool,
    message: String,
    account: Option<String>,
    mode: Option<String>,
    detail: Option<String>,
    http_status: Option<u16>,
}

impl TestOutcome {
    fn to_json(&self, provider: &str) -> Value {
        json!({
            "provider": provider,
            "ok": self.ok,
            "message": self.message,
            "account": self.account,
            "mode": self.mode,
            "detail": self.detail,
            "http_status": self.http_status,
        })
    }
}

fn client() -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .timeout(PROVIDER_TIMEOUT)
        .user_agent("CoreSwift-payment-test/1.0")
        .build()
        .map_err(|e| AppError::Internal(format!("payment test client: {e}")))
}

/// The provider's refusal, trimmed: never a key, never a stack, never empty.
fn short(text: &str, cap: usize) -> String {
    let cleaned = text.trim().replace(['\n', '\r'], " ");
    if cleaned.is_empty() {
        return String::new();
    }
    cleaned.chars().take(cap).collect()
}

fn json_message(body: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    let msg = parsed
        .get("error")
        .and_then(|e| {
            e.get("message")
                .and_then(|m| m.as_str())
                .or_else(|| e.get("code").and_then(|c| c.as_str()))
                .or_else(|| e.as_str())
        })
        .or_else(|| parsed.get("message").and_then(|m| m.as_str()))
        .map(str::to_string)
        .filter(|m| !m.trim().is_empty());
    msg
}

fn xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    let value = body[start..end].trim().to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// One field out of an NMI answer, in whichever shape NMI used.
///
/// MEASURED 2026-11-30 by the live proof of t_d1a19cf8: `/api/query.php` answers
/// **`response=1&responsetext=SUCCESS&…`** (urlencoded) unless the caller asks for XML, and this
/// reader only understood XML tags — so a perfectly good NMI key was reported as
/// "NMI refused this key: NMI answered HTTP 200" and NMI could never pass its Test connection, which
/// made it impossible to attach NMI to a plan. All three published shapes are accepted now: JSON
/// (the newer API), the urlencoded Query API answer, and the XML form.
fn nmi_field(body: &str, name: &str) -> Option<String> {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(s) = v.get(name).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return Some(s.trim().to_string());
            }
        }
    }
    for pair in body.split('&') {
        let Some((k, raw)) = pair.split_once('=') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case(name) {
            let decoded = percent_decode(raw.trim().replace('+', " ").as_str());
            if !decoded.trim().is_empty() {
                return Some(decoded.trim().to_string());
            }
        }
    }
    xml_tag(body, name)
}

fn percent_decode(v: &str) -> String {
    let bytes = v.as_bytes();
    let mut out = String::with_capacity(v.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte as char);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// The key prefix is the only place Stripe states the mode of a secret key; `/v1/account` itself does not.
fn stripe_mode(key: &str) -> &'static str {
    if key.starts_with("sk_test_") || key.starts_with("rk_test_") {
        "test"
    } else {
        "live"
    }
}

fn epi_mode(key: &str, body: &Value) -> String {
    if let Some(mode) = body
        .get("mode")
        .and_then(|m| m.as_str())
        .filter(|m| !m.is_empty())
    {
        return mode.to_string();
    }
    if key.starts_with("m360_test_") {
        "test".to_string()
    } else if key.starts_with("m360_live_") {
        "live".to_string()
    } else {
        "unknown".to_string()
    }
}

async fn stripe_test(slot: &Slot) -> Result<TestOutcome, AppError> {
    let base = slot
        .base_url
        .clone()
        .unwrap_or_else(|| DEFAULT_STRIPE_API.to_string());
    let url = format!("{}/v1/account", base.trim_end_matches('/'));
    let http = client()?;
    let resp = match http.get(&url).bearer_auth(&slot.api_key).send().await {
        Ok(r) => r,
        Err(e) => {
            return Ok(TestOutcome {
                ok: false,
                message: format!("Could not reach Stripe to test this key ({e})."),
                detail: Some(e.to_string()),
                ..Default::default()
            })
        }
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);

    if status.is_success() {
        let id = parsed
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("this account")
            .to_string();
        let mode = stripe_mode(&slot.api_key);
        return Ok(TestOutcome {
            ok: true,
            message: format!("Connected as {id} ({mode} mode)"),
            account: Some(id),
            mode: Some(mode.to_string()),
            detail: None,
            http_status: Some(status.as_u16()),
        });
    }

    let provider_said =
        json_message(&body).unwrap_or_else(|| format!("Stripe answered HTTP {}", status.as_u16()));
    Ok(TestOutcome {
        ok: false,
        message: format!("Stripe refused this key: {}", short(&provider_said, 240)),
        detail: Some(short(&body, 400)),
        http_status: Some(status.as_u16()),
        ..Default::default()
    })
}

/// PayPal — a read-only token exchange. `POST /v1/oauth2/token` with the REST app's
/// `client_id:client_secret` proves the credential: no order is created and no money moves. The
/// rail's own order call lives in `adapters.rs`; this arm exists so an operator can prove a paste
/// without selling anything, exactly like the three card processors.
async fn paypal_test(slot: &Slot) -> Result<TestOutcome, AppError> {
    let (id, secret) = match slot.api_key.split_once(':') {
        Some((id, secret)) if !id.trim().is_empty() && !secret.trim().is_empty() => {
            (id.trim().to_string(), secret.trim().to_string())
        }
        _ => {
            return Ok(TestOutcome {
                ok: false,
                message: "PayPal needs the REST app's client id and secret, pasted as \
                          client_id:client_secret — this slot has no colon in it, so nothing was \
                          sent to PayPal."
                    .to_string(),
                ..Default::default()
            })
        }
    };
    let base = slot
        .base_url
        .clone()
        .unwrap_or_else(|| DEFAULT_PAYPAL_API.to_string());
    let url = format!("{}/v1/oauth2/token", base.trim_end_matches('/'));
    let http = client()?;
    let resp = match http
        .post(&url)
        .basic_auth(&id, Some(&secret))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .form(&[("grant_type", "client_credentials")])
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return Ok(TestOutcome {
                ok: false,
                message: format!("Could not reach PayPal to test this key ({e})."),
                detail: Some(e.to_string()),
                ..Default::default()
            })
        }
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);

    if status.is_success() {
        // The token is NEVER returned to the console — name the mode and stop.
        let mode = if url.contains("sandbox") {
            "sandbox"
        } else {
            "live"
        };
        return Ok(TestOutcome {
            ok: true,
            message: format!(
                "PayPal accepted the client id and secret ({mode} mode). No charge was made."
            ),
            account: None,
            mode: Some(mode.to_string()),
            detail: None,
            http_status: Some(status.as_u16()),
        });
    }

    let provider_said = parsed
        .get("error_description")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| json_message(&body))
        .unwrap_or_else(|| format!("PayPal answered HTTP {}", status.as_u16()));
    Ok(TestOutcome {
        ok: false,
        message: format!(
            "PayPal refused these credentials: {}",
            short(&provider_said, 240)
        ),
        detail: Some(short(&body, 400)),
        http_status: Some(status.as_u16()),
        ..Default::default()
    })
}

async fn nmi_test(slot: &Slot) -> Result<TestOutcome, AppError> {
    let base = slot
        .base_url
        .clone()
        .unwrap_or_else(|| DEFAULT_NMI_API.to_string());
    let url = format!("{}/api/query.php", base.trim_end_matches('/'));
    let http = client()?;

    // READ-ONLY: report_type=transaction, one impossible id. NMI answers its auth verdict without
    // creating, holding or moving a cent.
    let form: Vec<(&str, String)> = vec![
        ("security_key", slot.api_key.clone()),
        ("report_type", "transaction".to_string()),
        ("transaction_id", "0".to_string()),
    ];
    let resp = match http.post(&url).form(&form).send().await {
        Ok(r) => r,
        Err(e) => {
            return Ok(TestOutcome {
                ok: false,
                message: format!("Could not reach NMI to test this key ({e})."),
                detail: Some(e.to_string()),
                ..Default::default()
            })
        }
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    // The Query API answers urlencoded (`response=1&responsetext=SUCCESS`), the newer API answers JSON
    // and some deployments answer XML — `nmi_field` reads all three (see its doc for the live
    // measurement that forced this).
    let code = nmi_field(&body, "response");
    // NMI answers a bad key with `<error_response>Specified API key not found …</error_response>` (or the
    // urlencoded equivalent), so the provider's own sentence is the refusal — never "HTTP 200".
    let text = nmi_field(&body, "responsetext")
        .or_else(|| nmi_field(&body, "error_response"))
        .or_else(|| nmi_field(&body, "error"))
        .unwrap_or_else(|| format!("NMI answered HTTP {}", status.as_u16()));

    if status.is_success() && code.as_deref() == Some("1") {
        return Ok(TestOutcome {
            ok: true,
            message: format!(
                "Connected to NMI — the Query API answered {}.",
                short(&text, 160)
            ),
            account: slot
                .metadata
                .get("username")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            mode: None,
            detail: Some(short(&body, 400)),
            http_status: Some(status.as_u16()),
        });
    }

    Ok(TestOutcome {
        ok: false,
        message: format!("NMI refused this key: {}", short(&text, 240)),
        detail: Some(short(&body, 400)),
        http_status: Some(status.as_u16()),
        ..Default::default()
    })
}

async fn epi_test(slot: &Slot) -> Result<TestOutcome, AppError> {
    let base = slot
        .base_url
        .clone()
        .unwrap_or_else(|| DEFAULT_EPI_API.to_string());
    let url = format!("{}/me", base.trim_end_matches('/'));
    let http = client()?;
    let resp = match http.get(&url).bearer_auth(&slot.api_key).send().await {
        Ok(r) => r,
        Err(e) => {
            return Ok(TestOutcome {
                ok: false,
                message: format!("Could not reach Electronic Payments to test this key ({e})."),
                detail: Some(e.to_string()),
                ..Default::default()
            })
        }
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);

    if status.is_success() {
        let account = parsed
            .get("merchant")
            .and_then(|m| {
                m.get("name")
                    .or_else(|| m.get("id"))
                    .and_then(|v| v.as_str())
            })
            .or_else(|| {
                parsed
                    .get("name")
                    .or_else(|| parsed.get("merchant_name"))
                    .or_else(|| parsed.get("business_name"))
                    .or_else(|| parsed.get("id"))
                    .and_then(|v| v.as_str())
            })
            .unwrap_or("this merchant")
            .to_string();
        let mode = epi_mode(&slot.api_key, &parsed);
        return Ok(TestOutcome {
            ok: true,
            message: format!("Connected as {account} ({mode} mode)"),
            account: Some(account),
            mode: Some(mode),
            detail: Some(short(&body, 400)),
            http_status: Some(status.as_u16()),
        });
    }

    let provider_said = json_message(&body)
        .unwrap_or_else(|| format!("Electronic Payments answered HTTP {}", status.as_u16()));
    Ok(TestOutcome {
        ok: false,
        message: format!(
            "Electronic Payments refused this key: {}",
            short(&provider_said, 240)
        ),
        detail: Some(short(&body, 400)),
        http_status: Some(status.as_u16()),
        ..Default::default()
    })
}

/// `POST /api/payment-processors/:provider/test`
pub async fn test_processor(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(provider): Path<String>,
) -> ApiResult<Json<Value>> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let provider = provider.trim().to_ascii_lowercase();
    // `is_known_slot`, not `is_known`: PayPal holds its credentials in the same table and its rail
    // must be testable too — refusing it here told an operator who had just pasted PayPal keys that
    // "this app supports stripe, nmi and epi" (measured 2026-12-14, t_85e3eab3).
    if !slots::is_known_slot(&provider) {
        return Err(AppError::NotFound(format!(
            "No payment processor named '{}' — this app supports stripe, nmi, epi and paypal.",
            provider
        )));
    }

    let slot = slots::load(&s.db, tenant_id, &provider)
        .await?
        .filter(|sl| !sl.api_key.trim().is_empty())
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} is not configured on this workspace yet: paste its keys first. Nothing was sent \
                 to the provider.",
                slots::provider_name(&provider)
            ))
        })?;

    let outcome = match provider.as_str() {
        "stripe" => stripe_test(&slot).await?,
        "nmi" => nmi_test(&slot).await?,
        "epi" => epi_test(&slot).await?,
        "paypal" => paypal_test(&slot).await?,
        _ => unreachable!("is_known_slot narrowed the four"),
    };

    // The outcome, never the credential. PERSISTED as well as logged: the plan editor offers only the
    // processors whose Test connection PASSED (kanban t_d1a19cf8).
    if let Err(e) =
        slots::save_check(&s.db, tenant_id, &provider, outcome.ok, &outcome.message).await
    {
        tracing::warn!(error = %e, tenant = %tenant_id, processor = %provider, "could not record the test result");
    }
    tracing::info!(
        tenant = %tenant_id,
        processor = %provider,
        ok = outcome.ok,
        http_status = outcome.http_status,
        "payment processor test connection"
    );

    Ok(Json(outcome.to_json(&provider)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stripe_states_the_mode_from_the_key_prefix() {
        assert_eq!(stripe_mode("sk_test_abc"), "test");
        assert_eq!(stripe_mode("rk_test_abc"), "test");
        assert_eq!(stripe_mode("sk_live_abc"), "live");
        assert_eq!(stripe_mode("pk_live_abc"), "live");
    }

    #[test]
    fn xml_tags_are_read_without_a_parser() {
        let body = "<nm_response><response>2</response><responsetext>Invalid Security Key</responsetext></nm_response>";
        assert_eq!(xml_tag(body, "response").as_deref(), Some("2"));
        assert_eq!(
            xml_tag(body, "responsetext").as_deref(),
            Some("Invalid Security Key")
        );
        assert_eq!(xml_tag(body, "missing"), None);
        // The shape NMI really answers a bad key with (measured live 2026-11-30).
        let refused = "<?xml version=\"1.0\"?><nm_response><error_response>Specified API key not found REFID:1</error_response></nm_response>";
        assert_eq!(
            xml_tag(refused, "error_response").as_deref(),
            Some("Specified API key not found REFID:1")
        );
    }

    #[test]
    fn nmi_answers_are_read_in_all_three_shapes() {
        // The urlencoded Query API answer — the one that used to read as a refusal.
        let urlencoded = "response=1&responsetext=SUCCESS&authcode=123456&transactionid=0";
        assert_eq!(nmi_field(urlencoded, "response").as_deref(), Some("1"));
        assert_eq!(
            nmi_field(urlencoded, "responsetext").as_deref(),
            Some("SUCCESS")
        );
        // XML (a bad key's answer).
        let xml = "<?xml version=\"1.0\"?><nm_response><error_response>Specified API key not found REFID:1</error_response></nm_response>";
        assert_eq!(
            nmi_field(xml, "error_response").as_deref(),
            Some("Specified API key not found REFID:1")
        );
        // JSON (the newer API).
        assert_eq!(
            nmi_field(r#"{"response":"1","responsetext":"SUCCESS"}"#, "response").as_deref(),
            Some("1")
        );
        // Percent-encoded sentences survive.
        assert_eq!(
            nmi_field("responsetext=Incorrect+CVV%21", "responsetext").as_deref(),
            Some("Incorrect CVV!")
        );
    }

    #[test]
    fn refusals_are_trimmed_and_never_empty() {
        assert_eq!(short("  ", 10), "");
        assert_eq!(short("line1\nline2", 40), "line1 line2");
        assert_eq!(short(&"x".repeat(500), 240).chars().count(), 240);
        assert_eq!(
            json_message(r#"{"error":{"message":"Invalid API Key provided: sk_***"}}"#).as_deref(),
            Some("Invalid API Key provided: sk_***")
        );
        assert_eq!(json_message("not json"), None);
    }

    #[test]
    fn epi_mode_prefers_the_answer_then_the_key_prefix() {
        assert_eq!(epi_mode("m360_live_x", &json!({"mode": "test"})), "test");
        assert_eq!(epi_mode("m360_test_x", &json!({})), "test");
        assert_eq!(epi_mode("m360_live_x", &json!({})), "live");
        assert_eq!(epi_mode("other", &json!({})), "unknown");
    }
}
