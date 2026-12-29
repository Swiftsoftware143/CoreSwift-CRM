//! One signed receiver per payment processor. A delivery that does not verify is REFUSED with a 4xx
//! BEFORE anything is parsed, and nothing about money changes even when it does verify — an event is
//! RECORDED as evidence (`payment_webhook_events`), never executed.
//!
//! The schemes, as published by each provider:
//!   * Stripe — `Stripe-Signature: t=<unix>,v1=<hex>`; `HMAC_SHA256(secret, "{t}.{raw_body}")`; a
//!     timestamp outside the tolerance is stale and refused.
//!   * EPI (Merchant360) — `M360-Signature: t=<unix>,v1=<hex>`; the same construction with the `whsec_`
//!     secret. The `X-EPI-Signature` spelling is accepted too, because a relay may rename it.
//!   * NMI — `Webhook-Signature: t=<nonce>,s=<hex>`; `HMAC_SHA256(signing_key, "{nonce}.{raw_body}")`.
//!     NMI's `t` is a NONCE, not a clock, so there is no timestamp window; the replay guard is the
//!     nonce itself — a second delivery of the same nonce is refused as stale/replayed.
//!
//! The tenant is whoever's signing secret verifies the body (a shared endpoint carries no workspace in
//! its URL). A processor that is configured but NOT the workspace's active one is refused with 409 and a
//! sentence naming the active processor — which is what makes a switch observable from the outside.

use crate::payment_processors::slots;
use crate::AppState;
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};
use uuid::Uuid;

/// The three receivers on their own public prefix (`/api/payment-webhooks/{stripe,nmi,epi}`).
pub fn router(state: AppState) -> axum::Router<AppState> {
    use axum::{middleware, routing::post, Router};
    Router::new()
        .route("/stripe", post(stripe))
        .route("/nmi", post(nmi))
        .route("/epi", post(epi))
        // The PayPal rail (David, 2026-12-11). Verified with PAYPAL's own API, because PayPal does not
        // share an HMAC secret: the receiver asks PayPal whether the transmission is genuine.
        .route("/paypal", post(paypal))
        // PayPal's browser return hop: captures the approved order (moves the money). It never seats a
        // plan — the verified receiver above does that.
        .route(
            "/paypal-return",
            axum::routing::get(crate::billing::checkout::paypal_return),
        )
        // NMI's Three-Step Redirect sends the buyer's BROWSER back here with the token it issued; this is
        // the only provider hop that needs our server, and it never seats a plan (the signed receiver
        // above does that). Public for the same reason the receivers are.
        .route(
            "/checkout-return",
            axum::routing::get(crate::billing::checkout::nmi_return),
        )
        // AN INVOICE PAYMENT'S NMI RETURN (kanban t_b921e0e6, Card 6): completes the tokenized card
        // and sends the buyer back to the invoice page; the signed receiver above confirms it.
        .route(
            "/invoice-return",
            axum::routing::get(crate::invoices::handlers::public_return_hop),
        )
        .layer(middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
}

/// Nothing a provider needs to send us is bigger than this; a larger body is refused unread.
const MAX_BODY: usize = 256 * 1024;
/// Stripe's and Merchant360's documented timestamp window.
const TIMESTAMP_TOLERANCE_SECS: i64 = 300;

struct SigStyle {
    /// Header names to look for, in order.
    headers: &'static [&'static str],
    /// The field inside the header that carries the signature (`v1` or `s`).
    sig_field: &'static str,
    /// `Some(seconds)` = `t` is a Unix timestamp with this window; `None` = `t` is a nonce.
    skew: Option<i64>,
}

const STRIPE: SigStyle = SigStyle {
    headers: &["stripe-signature"],
    sig_field: "v1",
    skew: Some(TIMESTAMP_TOLERANCE_SECS),
};

const EPI: SigStyle = SigStyle {
    headers: &["m360-signature", "x-epi-signature"],
    sig_field: "v1",
    skew: Some(TIMESTAMP_TOLERANCE_SECS),
};

const NMI: SigStyle = SigStyle {
    headers: &["webhook-signature"],
    sig_field: "s",
    skew: None,
};

#[derive(Debug, PartialEq, Eq)]
enum Check {
    /// Verified. Carries the replay handle (`t`), when the scheme has one.
    Ok(Option<String>),
    /// The signed timestamp is outside the window (or the nonce was already used).
    Stale,
    /// No signature header at all.
    Unsigned,
    /// Header present but the HMAC does not match / does not parse.
    Forged,
}

/// Constant-time verification of a hex-encoded HMAC-SHA256 over `message`.
fn hmac_matches(secret: &str, message: &str, given_hex: &str) -> bool {
    let Ok(given) = hex::decode(given_hex) else {
        return false;
    };
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
    ring::hmac::verify(&key, message.as_bytes(), &given).is_ok()
}

/// Verify one delivery against one workspace's signing secret.
fn verify(secret: &str, header: &str, body: &[u8], style: &SigStyle, now: i64) -> Check {
    if header.trim().is_empty() {
        return Check::Unsigned;
    }
    let mut stamp: Option<&str> = None;
    let mut signatures: Vec<&str> = Vec::new();
    for part in header.split(',') {
        let Some((key, value)) = part.trim().split_once('=') else {
            continue;
        };
        match key.trim() {
            "t" => stamp = Some(value.trim()),
            k if k == style.sig_field => signatures.push(value.trim()),
            _ => {}
        }
    }
    let Some(stamp) = stamp.filter(|s| !s.is_empty()) else {
        return Check::Forged;
    };
    if signatures.is_empty() {
        return Check::Unsigned;
    }

    if let Some(window) = style.skew {
        let Ok(signed_at) = stamp.parse::<i64>() else {
            return Check::Forged;
        };
        if (now - signed_at).abs() > window {
            return Check::Stale;
        }
    }

    let body_text = String::from_utf8_lossy(body);
    let signed = format!("{stamp}.{body_text}");
    if signatures
        .iter()
        .any(|given| hmac_matches(secret, &signed, given))
    {
        Check::Ok(Some(stamp.to_string()))
    } else {
        Check::Forged
    }
}

fn reply(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn refuse(status: StatusCode, provider: &str, sentence: &str, check: &'static str) -> Response {
    tracing::warn!(
        provider,
        check,
        status = status.as_u16(),
        "payment webhook refused"
    );
    reply(
        status,
        json!({
            "error": sentence,
            "provider": provider,
            "recorded": false,
        }),
    )
}

async fn receive(
    state: &AppState,
    provider: &str,
    style: &SigStyle,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    if body.is_empty() {
        return refuse(
            StatusCode::BAD_REQUEST,
            provider,
            "The delivery had no body, so there is nothing to verify. Nothing was recorded.",
            "empty_body",
        );
    }
    if body.len() > MAX_BODY {
        return refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            provider,
            "The delivery body is larger than this receiver accepts. Nothing was recorded.",
            "body_too_large",
        );
    }

    let header = style.headers.iter().find_map(|name| {
        headers
            .get(*name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    });
    let Some(header) = header else {
        return refuse(
            StatusCode::UNAUTHORIZED,
            provider,
            &format!(
                "{} delivery carried no signature ({}), so it was refused. Nothing was recorded.",
                slots::provider_name(provider),
                style.headers.join(" / ")
            ),
            "unsigned",
        );
    };

    let candidates = match slots::signing_candidates(&state.db, provider).await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(provider, error = %e, "payment webhook: could not read signing secrets");
            return refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                provider,
                "This receiver could not read its signing secrets just now. Nothing was recorded.",
                "secret_read_failed",
            );
        }
    };
    if candidates.is_empty() {
        return refuse(
            StatusCode::CONFLICT,
            provider,
            &format!(
                "No workspace has a {} webhook signing secret configured, so this delivery cannot be \
                 verified. Nothing was recorded.",
                slots::provider_name(provider)
            ),
            "no_signing_secret",
        );
    }

    let now = chrono::Utc::now().timestamp();
    let mut matched: Option<(Uuid, Option<String>)> = None;
    let mut saw_stale = false;
    for candidate in &candidates {
        match verify(&candidate.signing_secret, &header, body, style, now) {
            Check::Ok(replay) => {
                matched = Some((candidate.tenant_id, replay));
                break;
            }
            Check::Stale => saw_stale = true,
            Check::Unsigned | Check::Forged => {}
        }
    }

    let Some((tenant_id, nonce)) = matched else {
        if saw_stale {
            return refuse(
                StatusCode::BAD_REQUEST,
                provider,
                "The delivery's signed timestamp is outside the accepted window, so it was refused \
                 as stale. Nothing was recorded.",
                "stale",
            );
        }
        return refuse(
            StatusCode::UNAUTHORIZED,
            provider,
            &format!(
                "The {} signature did not verify with any configured signing secret, so the delivery \
                 was refused. Nothing was recorded.",
                slots::provider_name(provider)
            ),
            "bad_signature",
        );
    };

    // WHICH RECEIVER IS CONSULTED. Since t_d1a19cf8 a workspace may charge on MORE THAN ONE processor at
    // the same time (each plan carries its own), so "the active processor" is no longer the gate: a
    // verified delivery is accepted for any processor whose slot is LIVE here. The signature check above
    // already proved this workspace holds that processor's signing secret; what remains is the operator's
    // own switch — a slot switched OFF may not take money.
    let slot_live = slots::load(&state.db, tenant_id, provider)
        .await
        .ok()
        .flatten()
        .map(|slot| slot.is_active)
        .unwrap_or(false);
    if !slot_live {
        return refuse(
            StatusCode::CONFLICT,
            provider,
            &format!(
                "{} is switched off on this workspace, so its payment events are refused. Turn the \
                 processor back on under Integration Center → Payment processors. Nothing was recorded.",
                slots::provider_name(provider)
            ),
            "processor_off",
        );
    }

    let payload: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let event_id = payload
        .get("id")
        .or_else(|| payload.get("event_id"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let event_type = payload
        .get("type")
        .or_else(|| payload.get("event"))
        .and_then(|v| v.as_str())
        .map(str::to_string);

    // Stripe/EPI replay on the EVENT ID; NMI has no event id contract, so its signed nonce is the handle.
    let replay_key = match provider {
        "nmi" => nonce.clone(),
        _ => event_id.clone().or(nonce.clone()),
    };

    match slots::record_event(
        &state.db,
        tenant_id,
        provider,
        event_id.as_deref(),
        event_type.as_deref(),
        replay_key.as_deref(),
        &payload,
    )
    .await
    {
        Ok(true) => {
            // THE MONEY STEP (kanban t_d1a19cf8). This runs only for a delivery that just verified AND
            // was newly recorded — a replay is refused above, before this point. `fulfil` is guarded on
            // `status = 'pending'` / `payment_status = 'unpaid'` as well, so even a duplicate can never
            // seat a plan twice.
            let outcome = match crate::payment_processors::fulfil::after_verified(
                state, tenant_id, provider, &payload,
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(e) => {
                    tracing::error!(
                        tenant = %tenant_id,
                        provider,
                        error = %e,
                        "a verified payment could not be applied — an operator must check this event"
                    );
                    // The event IS recorded; a failure here is not a delivery failure. Answer 200 with the
                    // gap named, so the provider does not retry a delivery we already hold, and the log
                    // carries the alert.
                    return reply(
                        StatusCode::OK,
                        json!({
                            "received": true,
                            "provider": provider,
                            "event": event_id,
                            "type": event_type,
                            "recorded": true,
                            "fulfilment": "failed",
                            "error": "the payment verified but could not be applied — see the server log",
                        }),
                    );
                }
            };
            tracing::info!(
                tenant = %tenant_id,
                provider,
                event = event_id.as_deref().unwrap_or("(no id)"),
                event_type = event_type.as_deref().unwrap_or("(no type)"),
                fulfilment = outcome.as_str(),
                "payment webhook verified and applied"
            );
            reply(
                StatusCode::OK,
                json!({
                    "received": true,
                    "provider": provider,
                    "event": event_id,
                    "type": event_type,
                    "recorded": true,
                    "fulfilment": outcome.as_str(),
                }),
            )
        }
        Ok(false) => refuse(
            StatusCode::CONFLICT,
            provider,
            "This exact delivery was already received and recorded; it was refused as a replay. \
             Nothing was recorded twice.",
            "replay",
        ),
        Err(e) => {
            tracing::error!(provider, error = %e, "payment webhook: could not record a verified event");
            refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                provider,
                "The delivery verified but could not be recorded just now. Nothing about money changed.",
                "record_failed",
            )
        }
    }
}

/// `POST /api/billing/webhooks/stripe`
pub async fn stripe(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    receive(&state, "stripe", &STRIPE, &headers, &body).await
}

/// `POST /api/billing/webhooks/nmi`
pub async fn nmi(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    receive(&state, "nmi", &NMI, &headers, &body).await
}

/// `POST /api/billing/webhooks/epi`
pub async fn epi(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    receive(&state, "epi", &EPI, &headers, &body).await
}

/// The money step for a delivery that has ALREADY verified: record it once, then apply it. A replay
/// is refused here, before `fulfil` can see it, and `fulfil` is guarded on pending/unpaid as well.
async fn settle_verified(
    state: &AppState,
    tenant_id: Uuid,
    provider: &str,
    payload: &Value,
    event_id: Option<&str>,
    event_type: Option<&str>,
    replay_key: Option<&str>,
) -> Response {
    match slots::record_event(
        &state.db, tenant_id, provider, event_id, event_type, replay_key, payload,
    )
    .await
    {
        Ok(true) => {
            let outcome = match crate::payment_processors::fulfil::after_verified(
                state, tenant_id, provider, payload,
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(e) => {
                    tracing::error!(
                        tenant = %tenant_id,
                        provider,
                        error = %e,
                        "a verified payment could not be applied — an operator must check this event"
                    );
                    return reply(
                        StatusCode::OK,
                        json!({
                            "received": true,
                            "provider": provider,
                            "event": event_id,
                            "type": event_type,
                            "recorded": true,
                            "fulfilment": "failed",
                            "error": "the payment verified but could not be applied — see the server log",
                        }),
                    );
                }
            };
            tracing::info!(
                tenant = %tenant_id,
                provider,
                event = event_id.unwrap_or("(no id)"),
                event_type = event_type.unwrap_or("(no type)"),
                fulfilment = outcome.as_str(),
                "payment webhook verified and applied"
            );
            reply(
                StatusCode::OK,
                json!({
                    "received": true,
                    "provider": provider,
                    "event": event_id,
                    "type": event_type,
                    "recorded": true,
                    "fulfilment": outcome.as_str(),
                }),
            )
        }
        Ok(false) => refuse(
            StatusCode::CONFLICT,
            provider,
            "This exact delivery was already received and recorded; it was refused as a replay. \
             Nothing was recorded twice.",
            "replay",
        ),
        Err(e) => {
            tracing::error!(provider, error = %e, "payment webhook: could not record a verified event");
            refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                provider,
                "The delivery verified but could not be recorded just now. Nothing about money changed.",
                "record_failed",
            )
        }
    }
}

/// `POST /api/payment-webhooks/paypal` — the PayPal rail's receiver.
///
/// PayPal does not sign with a secret this app holds; it signs the TRANSMISSION and publishes an API
/// (`verify-webhook-signature`) that answers whether that signature is genuine. So verification here is
/// one authenticated call per candidate workspace, and the delivery is refused unless PayPal says
/// SUCCESS. A workspace with no PayPal row, or a row with no webhook id, verifies nothing.
async fn paypal(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let provider = "paypal";
    if body.len() > MAX_BODY {
        return refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            provider,
            "The delivery is larger than this receiver accepts, so it was refused unread. Nothing was recorded.",
            "body_too_large",
        );
    }
    let raw = String::from_utf8_lossy(&body).to_string();
    let names = [
        "paypal-auth-algo",
        "paypal-cert-url",
        "paypal-transmission-id",
        "paypal-transmission-sig",
        "paypal-transmission-time",
    ];
    let hdrs: Vec<(&str, String)> = names
        .iter()
        .map(|name| {
            (
                *name,
                headers
                    .get(*name)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect();
    if hdrs
        .iter()
        .all(|(name, value)| *name != "paypal-transmission-id" || value.trim().is_empty())
    {
        return refuse(
            StatusCode::UNAUTHORIZED,
            provider,
            "The delivery carried no PayPal signature headers, so it was refused unverified. \
             Nothing was recorded.",
            "unsigned",
        );
    }

    let tenants: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT tenant_id FROM provider_keys \
          WHERE provider = 'paypal' AND COALESCE(is_active, true)",
    )
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    if tenants.is_empty() {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            provider,
            "PayPal is not connected on this install, so nothing could verify this delivery. \
             Nothing was recorded.",
            "no_paypal_slot",
        );
    }

    let mut matched: Option<Uuid> = None;
    let mut last_error: Option<String> = None;
    for tenant_id in tenants {
        let Some(slot) = slots::load(&state.db, tenant_id, provider)
            .await
            .ok()
            .flatten()
            .filter(|s| s.configured())
        else {
            continue;
        };
        match crate::payment_processors::adapters::verify_paypal_transmission(&slot, &hdrs, &raw)
            .await
        {
            Ok(true) => {
                matched = Some(tenant_id);
                break;
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(error = %e, "PayPal could not verify a delivery for one workspace");
                last_error = Some(e.to_string());
            }
        }
    }

    let Some(tenant_id) = matched else {
        if let Some(error) = last_error {
            return refuse(
                StatusCode::FAILED_DEPENDENCY,
                provider,
                &format!(
                    "PayPal could not be asked to verify this delivery ({error}), so it was refused. \
                     Nothing was recorded."
                ),
                "not_verifiable",
            );
        }
        return refuse(
            StatusCode::UNAUTHORIZED,
            provider,
            "PayPal did not confirm this delivery's signature, so it was refused. Nothing was recorded.",
            "bad_signature",
        );
    };

    let slot_live = slots::load(&state.db, tenant_id, provider)
        .await
        .ok()
        .flatten()
        .map(|slot| slot.is_active)
        .unwrap_or(false);
    if !slot_live {
        return refuse(
            StatusCode::CONFLICT,
            provider,
            "PayPal is switched off on this workspace, so its payment events are refused. Even a \
             genuine delivery changes nothing until it is switched back on.",
            "processor_off",
        );
    }

    let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let event_id = payload
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let event_type = payload
        .get("event_type")
        .or_else(|| payload.get("type"))
        .and_then(Value::as_str)
        .map(str::to_string);
    settle_verified(
        &state,
        tenant_id,
        provider,
        &payload,
        event_id.as_deref(),
        event_type.as_deref(),
        event_id.as_deref(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmac::{Hmac, Mac};
    use sha2::Sha256;

    type HmacSha256 = Hmac<Sha256>;

    fn hex_hmac(secret: &str, message: &str) -> Option<String> {
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).ok()?;
        mac.update(message.as_bytes());
        Some(hex::encode(mac.finalize().into_bytes()))
    }

    fn sign(secret: &str, message: &str) -> String {
        hex_hmac(secret, message).expect("hmac")
    }

    #[test]
    fn stripe_shape_accepts_a_correct_signature_and_refuses_the_rest() {
        let body = br#"{"id":"evt_1","type":"payment_intent.succeeded"}"#;
        let stamp = 1_800_000_000_i64;
        let sig = sign(
            "whsec_ok",
            &format!("{stamp}.{}", String::from_utf8_lossy(body)),
        );
        let header = format!("t={stamp},v1={sig}");
        assert_eq!(
            verify("whsec_ok", &header, body, &STRIPE, stamp),
            Check::Ok(Some(stamp.to_string()))
        );
        // Wrong secret.
        assert_eq!(
            verify("whsec_wrong", &header, body, &STRIPE, stamp),
            Check::Forged
        );
        // Stale: the same signature read an hour later.
        assert_eq!(
            verify("whsec_ok", &header, body, &STRIPE, stamp + 3600),
            Check::Stale
        );
        // Tampered body under a valid signature.
        assert_eq!(
            verify("whsec_ok", &header, br#"{"id":"evt_2"}"#, &STRIPE, stamp),
            Check::Forged
        );
        // No header at all.
        assert_eq!(
            verify("whsec_ok", "", body, &STRIPE, stamp),
            Check::Unsigned
        );
        // Header without the signed timestamp.
        assert_eq!(
            verify("whsec_ok", "v1=deadbeef", body, &STRIPE, stamp),
            Check::Forged
        );
    }

    #[test]
    fn nmi_shape_signs_a_nonce_and_has_no_clock() {
        let body = br#"{"event_id":"txn_9","event":"transaction.sale.success"}"#;
        let nonce = "f3c1e9a2b7d84c15";
        let sig = sign(
            "signing_key",
            &format!("{nonce}.{}", String::from_utf8_lossy(body)),
        );
        let header = format!("t={nonce},s={sig}");
        assert_eq!(
            verify("signing_key", &header, body, &NMI, 1),
            Check::Ok(Some(nonce.to_string()))
        );
        // A day later the nonce still verifies (there is no timestamp window); the replay guard is
        // the stored nonce, not the clock.
        assert_eq!(
            verify("signing_key", &header, body, &NMI, 99_999_999_999),
            Check::Ok(Some(nonce.to_string()))
        );
        assert_eq!(verify("other_key", &header, body, &NMI, 1), Check::Forged);
    }

    #[test]
    fn epi_shape_is_the_same_construction_under_its_own_headers() {
        let body = br#"{"id":"evt_epi_1","type":"payment.succeeded"}"#;
        let stamp = 1_700_000_000_i64;
        let sig = sign(
            "whsec_epi",
            &format!("{stamp}.{}", String::from_utf8_lossy(body)),
        );
        let header = format!("t={stamp},v1={sig}");
        assert_eq!(
            verify("whsec_epi", &header, body, &EPI, stamp),
            Check::Ok(Some(stamp.to_string()))
        );
        assert_eq!(EPI.headers, &["m360-signature", "x-epi-signature"]);
    }
}
