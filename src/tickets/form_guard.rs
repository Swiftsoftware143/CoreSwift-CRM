//! Bot traps and the spam hold for the two public form doors (kanban t_471d05c8).
//!
//! Measured 2026-12-31: in 14 days ZERO form spam landed here (the spam arrives by email to the
//! helpdesk inbox), but `POST /api/public/contact` and `POST /api/s/:tenant_id/ticket` had no trap
//! field, no submit timer and no captcha — only field validation and the general 120/min anonymous
//! API limiter. This module is the shared guard both doors call, in this order:
//!
//!   1. **Honeypot** (`website`): a hidden field a human never fills. Filled -> the caller gets the
//!      ordinary success shape and NOTHING is written.
//!   2. **Submit timer** (`form_ts`, ms epoch stamped when the form rendered): present and either
//!      under 3 seconds (a script that never rendered the page) or over 2 hours old (a replayed
//!      body) -> the same silent success. Absent -> the door still works, so legacy embeds and
//!      hand-rolled integrations are not broken by this change.
//!   3. **Turnstile** (optional): when the caller sends `turnstile_token`, it is verified
//!      server-side against Cloudflare's siteverify. A first-party page on the widget's own host
//!      list can render the widget; a customer-site widget cannot (its host is not on the
//!      Turnstile widget's domain list), so those doors rely on trap + timer + limit.
//!   4. **Spam hold** (content score): >= 2 links, a throwaway email domain (the vendored
//!      disposable list the helpdesk already uses) or repeated text. A held ticket is STORED with
//!      `spam_held = true` and its reason, never notified and never routed — a real lead is never
//!      lost, but the bell stays quiet.
//!
//! The per-IP ceiling (5 submissions/hour/IP per door) lives in `crate::rate_limiter` beside the
//! other governor limiters, keyed by the same trusted client IP.

use axum::http::HeaderMap;
use serde::Deserialize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A form filled faster than this never had a page render in front of a human.
pub const MIN_FILL_MS: i64 = 3_000;
/// A form older than this is a replayed body, not a person at the keyboard.
pub const MAX_FORM_AGE_MS: i64 = 2 * 60 * 60 * 1000;

/// Milliseconds since the Unix epoch — the clock both the rendered `form_ts` and this check use.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The honeypot or submit timer says this body came from a bot: answer success, write nothing.
///
/// `form_ts` absent (None) is a legacy embed and passes — the card keeps old callers working.
pub fn trap_triggered(website: Option<&str>, form_ts: Option<i64>, now_ms: i64) -> bool {
    if website.map(|w| !w.trim().is_empty()).unwrap_or(false) {
        return true;
    }
    match form_ts {
        Some(ts) => {
            let age = now_ms.saturating_sub(ts);
            age < MIN_FILL_MS || age > MAX_FORM_AGE_MS
        }
        None => false,
    }
}

/// Why a submission was held, in the order the card named the signals. Empty = not spam.
pub fn spam_reasons(subject: &str, message: &str, email: &str) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    if link_count(subject) + link_count(message) >= 2 {
        reasons.push("many_links");
    }
    if !email.trim().is_empty() && crate::helpdesk::junk::is_disposable_domain(email) {
        reasons.push("throwaway_email");
    }
    if repeated_text(subject, message) {
        reasons.push("repeated_text");
    }
    reasons
}

/// How many link-ish tokens the text carries: `http://`, `https://`, `www.` and markdown targets.
fn link_count(text: &str) -> usize {
    let lower = text.to_lowercase();
    let mut total = 0;
    for needle in ["http://", "https://", "www."] {
        total += lower.matches(needle).count();
    }
    total
}

/// Word tokens, lowercased, punctuation dropped.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// The same wording over and over: one word repeated 8+ times, any 3-word run repeated 3+ times,
/// or a message that is nothing but one or two distinct words."""
fn repeated_text(subject: &str, message: &str) -> bool {
    let ws = words(&format!("{subject} {message}"));
    if ws.len() < 6 {
        return false;
    }
    // A single word hammered home.
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for w in &ws {
        if w.len() >= 4 {
            let n = counts.entry(w.as_str()).or_insert(0);
            *n += 1;
            if *n >= 8 {
                return true;
            }
        }
    }
    // The same three-word run ("buy now cheap buy now cheap ...") three or more times.
    if ws.len() >= 9 {
        let mut trigrams: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for window in ws.windows(3) {
            let key = format!("{} {} {}", window[0], window[1], window[2]);
            let n = trigrams.entry(key).or_insert(0);
            *n += 1;
            if *n >= 3 {
                return true;
            }
        }
    }
    // A message made of almost nothing but the same token.
    let distinct: std::collections::HashSet<&str> = ws.iter().map(String::as_str).collect();
    distinct.len() <= 2 && ws.len() >= 8
}

/// Accept `form_ts` as a JSON number (ms epoch) or a numeric string; anything unparseable is None
/// so a legacy or hand-built body falls through to the normal door rather than being refused.
pub fn de_opt_i64<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match raw {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(serde_json::Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    })
}

/// The public site key of the first-party Turnstile widget, when this deployment has one.
pub fn turnstile_site_key() -> Option<String> {
    std::env::var("TURNSTILE_SITE_KEY")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn turnstile_secret() -> Option<String> {
    std::env::var("TURNSTILE_SECRET_KEY")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[derive(Deserialize)]
struct SiteVerify {
    success: bool,
}

/// Verify a Turnstile token when the caller sent one. No token = pass (the check is optional on
/// these doors); a token that is present must verify, and a missing key or an unreachable Cloudflare
/// refuses rather than pretending a human was checked.
pub async fn verify_turnstile(
    token: Option<&str>,
    headers: &HeaderMap,
) -> Result<(), crate::errors::AppError> {
    let Some(token) = token.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(());
    };
    let Some(secret) = turnstile_secret() else {
        tracing::warn!(
            "turnstile token presented on a public form door but TURNSTILE_SECRET_KEY is not configured"
        );
        return Err(crate::errors::AppError::ServiceUnavailable(
            "We could not confirm the human check just now because this site has no verification \
             key configured yet. Please email us directly and we will answer."
                .to_string(),
        ));
    };

    let mut form: Vec<(&str, String)> = vec![("secret", secret), ("response", token.to_string())];
    let ip = crate::rate_limiter::client_ip_from_headers(headers).to_string();
    form.push(("remoteip", ip));

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let answer = client
        .post("https://challenges.cloudflare.com/turnstile/v0/siteverify")
        .form(&form)
        .send()
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "turnstile siteverify unreachable - refusing (fail closed)");
            crate::errors::AppError::ServiceUnavailable(
                "We could not confirm the human check just now. Please try again in a moment."
                    .to_string(),
            )
        })?;

    if !answer.status().is_success() {
        tracing::warn!(status = %answer.status(), "turnstile siteverify answered non-2xx - refusing");
        return Err(crate::errors::AppError::ServiceUnavailable(
            "We could not confirm the human check just now. Please try again in a moment."
                .to_string(),
        ));
    }

    let body: SiteVerify = answer.json().await.map_err(|e| {
        tracing::warn!(error = %e, "turnstile siteverify body was not JSON - refusing");
        crate::errors::AppError::ServiceUnavailable(
            "We could not confirm the human check just now. Please try again in a moment."
                .to_string(),
        )
    })?;

    if body.success {
        Ok(())
    } else {
        Err(crate::errors::AppError::BadRequest(
            "The human check did not pass. Refresh the page and try once more.".to_string(),
        ))
    }
}
