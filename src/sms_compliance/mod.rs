//! SMS compliance — the inbound STOP / STOPALL / UNSUBSCRIBE / START / HELP keywords and the
//! local do-not-text list every text sender consults (kanban t_d9573c38, consent-layer arm G3).
//!
//! WHAT WAS MISSING. CoreSwift's SMS path had no consent gate and no keyword handling: an inbound
//! text was stored as an `sms.received` event and that was all, so a person who replied STOP kept
//! receiving texts, and nothing consulted the shared consent / suppression service before a text
//! left. This module is the local half:
//!
//! * `classify` reads one inbound text with the shared service's own vocabulary
//!   (`consent-domain::keywords`): STOP / STOPALL / UNSUBSCRIBE / QUIT / END / CANCEL / OPT OUT
//!   (and plain-language "stop texting me", "remove me", "wrong number") opt out; START / UNSTOP
//!   opts back in; HELP / INFO asks for help. A longer sentence that merely contains the word
//!   "stop" ("Can you stop by tomorrow?") is a conversation, not an opt-out.
//! * `suppress_local` writes the `sms_suppressions` row AND mirrors `contacts.sms_opt_in = false`,
//!   so the doors that already read that column agree with the list. `lift_local` is START.
//! * `handle_inbound_keyword` applies the keyword locally, then reports it to the shared consent
//!   service — the suppression for STOP / STOPALL, and a lift of the service's active suppression
//!   for START (the service allows a lift only for an account's `admin` credential; a `granted`
//!   event is refused for an operator/admin credential by design, and a grant does not lift a
//!   suppression anyway). A failed report is logged, never thrown at the person opting out: the
//!   local list already stops their texts.
//! * `gate` is the one check every text sender calls — before queueing AND again right before the
//!   provider is asked. Local list first (always active), then the shared consent layer's shadow
//!   answer: `must_block` stops the send, a missing record is logged and let through, an
//!   unreachable service stops the send (fail closed) — the same rules as the email gate.
//!
//! SHADOW ONLY. Nothing here flips the consent service into enforcement; the only sends it stops
//! on its own are numbers on the local do-not-text list.

use sqlx::PgPool;
use uuid::Uuid;

use crate::consent_layer::{self, CredentialSlot, Verdict};

/// The keyword a carrier and the shared consent service both require us to act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyword {
    /// Stop texts to this number (STOP / UNSUBSCRIBE / QUIT / END / CANCEL / OPT OUT).
    Stop,
    /// Stop contacting me in any way (STOPALL and the plain-language broad phrases).
    StopAll,
    /// Ask to receive texts again.
    Start,
    Help,
}

impl Keyword {
    pub fn as_str(&self) -> &'static str {
        match self {
            Keyword::Stop => "stop",
            Keyword::StopAll => "stopall",
            Keyword::Start => "start",
            Keyword::Help => "help",
        }
    }
}

/// A phone number is compared on its digits; a leading `+` or punctuation never decides.
pub fn normalize_phone(phone: &str) -> String {
    phone.chars().filter(char::is_ascii_digit).collect()
}

/// The key one number is stored under: its digits, with a leading US `1` dropped from an
/// 11-digit NANP number, so `+1 202 555 0150` and `(202) 555-0150` are the SAME row.
pub fn phone_key(phone: &str) -> String {
    let d = normalize_phone(phone);
    if d.len() == 11 && d.starts_with('1') {
        d[1..].to_string()
    } else {
        d
    }
}

/// Classify an inbound SMS body. Mirrors the shared service's own classifier
/// (`consent-domain/src/keywords.rs`) so CoreSwift and ConsentLayer read one text the same way.
pub fn classify(body: &str) -> Option<Keyword> {
    let words: Vec<String> = body
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase().replace(['\'', '’'], ""))
        .collect();
    if words.is_empty() {
        return None;
    }
    let text = words.join(" ");
    const BROAD: &[&str] = &[
        "stop contacting me",
        "do not contact me",
        "dont contact me",
        "never contact me",
        "do not contact",
        "stop all contact",
    ];
    const PHRASES: &[&str] = &[
        "stop texting",
        "stop messaging",
        "stop sending",
        "dont text",
        "do not text",
        "quit texting",
        "remove me",
        "take me off",
        "opt out",
        "opt me out",
        "unsubscribe",
        "leave me alone",
        "no more texts",
        "wrong number",
    ];
    if contains(&text, BROAD) {
        return Some(Keyword::StopAll);
    }
    let first = words.first().map(String::as_str).unwrap_or_default();
    if first == "stopall" || (first == "stop" && words.get(1).map(String::as_str) == Some("all")) {
        return Some(Keyword::StopAll);
    }
    match text.as_str() {
        "start" | "unstop" => return Some(Keyword::Start),
        "help" | "info" => return Some(Keyword::Help),
        _ => {}
    }
    if matches!(
        first,
        "stop" | "quit" | "end" | "revoke" | "cancel" | "unsubscribe" | "optout"
    ) && (words.len() <= 2 || first.starts_with("stop") || first == "unsubscribe")
        || contains(&text, PHRASES)
    {
        return Some(Keyword::Stop);
    }
    None
}

fn contains(text: &str, phrases: &[&str]) -> bool {
    let padded = format!(" {text} ");
    phrases.iter().any(|p| padded.contains(&format!(" {p} ")))
}

/// What the inbound handler did with one keyword text.
#[derive(Debug, Clone)]
pub struct KeywordAction {
    pub keyword: &'static str,
    /// `suppressed` | `lifted` | `none`
    pub local: &'static str,
    /// What the shared consent service said, in one short phrase (never a token or a body).
    pub service: String,
}

/// The local do-not-text answer for one number, with a plain-English reason. `None` = not on it.
pub async fn suppression(db: &PgPool, tenant_id: Uuid, phone: &str) -> Option<String> {
    let key = phone_key(phone);
    if key.len() < 7 {
        return None;
    }
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT scope, reason FROM sms_suppressions
          WHERE tenant_id = $1 AND phone = $2 AND lifted_at IS NULL
          ORDER BY CASE scope WHEN 'all' THEN 0 ELSE 1 END
          LIMIT 1",
    )
    .bind(tenant_id)
    .bind(&key)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    row.map(|(scope, reason)| {
        if scope == "all" {
            format!("the person asked not to be contacted (text {reason})")
        } else {
            format!("the person replied {reason} to a text")
        }
    })
}

/// Write the local do-not-text row for one number and mirror `contacts.sms_opt_in = false`.
/// `scope` is `sms` (STOP) or `all` (STOPALL). Returns the row id.
pub async fn suppress_local(
    db: &PgPool,
    tenant_id: Uuid,
    phone: &str,
    scope: &str,
    reason: &str,
    source: Option<&str>,
) -> Result<Uuid, sqlx::Error> {
    let key = phone_key(phone);
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO sms_suppressions (tenant_id, phone, scope, reason, source)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, phone, scope) DO UPDATE
            SET reason = EXCLUDED.reason,
                source = EXCLUDED.source,
                lifted_at = NULL,
                created_at = now()
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(&key)
    .bind(scope)
    .bind(reason)
    .bind(source)
    .fetch_one(db)
    .await?;
    let _ = sqlx::query(
        "UPDATE contacts
            SET sms_opt_in = false, sms_opt_in_at = now(),
                sms_opt_in_source = CASE WHEN $3 = 'all' THEN 'sms_stopall' ELSE 'sms_stop' END,
                updated_at = now()
          WHERE tenant_id = $1
            AND right(regexp_replace(coalesce(phone, ''), '\\D', '', 'g'), 10) = $2
            AND sms_opt_in IS DISTINCT FROM false",
    )
    .bind(tenant_id)
    .bind(&key)
    .bind(scope)
    .execute(db)
    .await;
    Ok(id)
}

/// START: lift every active local suppression for this number and set `contacts.sms_opt_in` true
/// again for the contacts that match it. Returns how many rows were lifted.
pub async fn lift_local(db: &PgPool, tenant_id: Uuid, phone: &str) -> Result<u64, sqlx::Error> {
    let key = phone_key(phone);
    let lifted = sqlx::query(
        "UPDATE sms_suppressions SET lifted_at = now()
          WHERE tenant_id = $1 AND phone = $2 AND lifted_at IS NULL",
    )
    .bind(tenant_id)
    .bind(&key)
    .execute(db)
    .await?
    .rows_affected();
    let _ = sqlx::query(
        "UPDATE contacts
            SET sms_opt_in = true, sms_opt_in_at = now(), sms_opt_in_source = 'sms_start',
                updated_at = now()
          WHERE tenant_id = $1
            AND right(regexp_replace(coalesce(phone, ''), '\\D', '', 'g'), 10) = $2
            AND sms_opt_in IS NOT TRUE",
    )
    .bind(tenant_id)
    .bind(&key)
    .execute(db)
    .await;
    Ok(lifted)
}

/// THE ONE SMS GATE — called before queueing and again right before the provider is asked.
///
/// 1. The local do-not-text list (always active — a STOP recorded here stops the next text even
///    when the shared consent service is not configured for this account).
/// 2. The shared consent layer's shadow answer for the phone: `must_block` stops the send, a
///    missing record is logged and let through, an unreachable service stops the send.
///
/// `None` = the text may go out. `Some(reason)` = stop it and use the sentence as the refusal.
pub async fn gate(db: &PgPool, tenant_id: Uuid, phone: &str, purpose: &str) -> Option<String> {
    if let Some(why) = suppression(db, tenant_id, phone).await {
        tracing::info!(tenant = %tenant_id, "SMS stopped by the local do-not-text list: {why}");
        return Some(format!(
            "This number has opted out of texts ({why}), so CoreSwift will not text it. Nothing was sent."
        ));
    }
    consent_layer::shadow_sms_gate_reason(db, tenant_id, phone, purpose).await
}

/// Apply one inbound text: handle a keyword, report it to the shared consent service, return what
/// happened. `None` when the text carries no keyword (an ordinary conversation).
pub async fn handle_inbound_keyword(
    db: &PgPool,
    tenant_id: Uuid,
    phone: &str,
    body: &str,
    provider_message_id: &str,
    received_at: chrono::DateTime<chrono::Utc>,
) -> Option<KeywordAction> {
    let keyword = classify(body)?;
    let captured_at = received_at.to_rfc3339();
    let key = phone_key(phone);
    let msg_id = if provider_message_id.trim().is_empty() {
        format!("local-{}", Uuid::new_v4())
    } else {
        provider_message_id.trim().to_string()
    };
    match keyword {
        Keyword::Help => Some(KeywordAction {
            keyword: "help",
            local: "none",
            service: "not sent (help has no permission event)".to_string(),
        }),
        Keyword::Stop | Keyword::StopAll => {
            let all = keyword == Keyword::StopAll;
            let scope = if all { "all" } else { "sms" };
            let local_reason = if all { "stopall" } else { "stop" };
            let local = match suppress_local(
                db,
                tenant_id,
                phone,
                scope,
                local_reason,
                Some(&msg_id),
            )
            .await
            {
                Ok(_) => "suppressed",
                Err(e) => {
                    tracing::error!(tenant = %tenant_id, error = %e, "SMS keyword: the local do-not-text row could not be written");
                    "error"
                }
            };
            let service =
                report_suppression(db, tenant_id, phone, &key, &msg_id, &captured_at, all).await;
            tracing::info!(
                tenant = %tenant_id,
                keyword = keyword.as_str(),
                local,
                service = %service,
                "inbound SMS keyword applied"
            );
            Some(KeywordAction {
                keyword: keyword.as_str(),
                local,
                service,
            })
        }
        Keyword::Start => {
            let local = match lift_local(db, tenant_id, phone).await {
                Ok(_) => "lifted",
                Err(e) => {
                    tracing::error!(tenant = %tenant_id, error = %e, "SMS keyword: the local do-not-text row could not be lifted");
                    "error"
                }
            };
            let service = report_start(db, tenant_id, phone, &key, &msg_id, &captured_at).await;
            tracing::info!(
                tenant = %tenant_id,
                keyword = "start",
                local,
                service = %service,
                "inbound SMS keyword applied"
            );
            Some(KeywordAction {
                keyword: "start",
                local,
                service,
            })
        }
    }
}

async fn report_suppression(
    db: &PgPool,
    tenant_id: Uuid,
    phone: &str,
    key: &str,
    msg_id: &str,
    captured_at: &str,
    stop_all: bool,
) -> String {
    let Some(client) =
        consent_layer::client_for_account(db, tenant_id, CredentialSlot::Operator).await
    else {
        return "not configured for this account".to_string();
    };
    let (channel, reason) = if stop_all {
        (None, "do_not_contact")
    } else {
        (Some("sms"), "opt_out")
    };
    let idempotency_key = format!("coreswift:sms:stop:{tenant_id}:{key}:{msg_id}");
    match client
        .record_suppression(
            "phone",
            phone,
            channel,
            reason,
            None,
            ("person", "inbound_text"),
            msg_id,
            captured_at,
            &idempotency_key,
        )
        .await
    {
        Ok(true) => "recorded".to_string(),
        Ok(false) => "already recorded".to_string(),
        Err(e) => {
            tracing::warn!(tenant = %tenant_id, "consent layer SMS opt-out report failed: {e}");
            format!("failed: {e}")
        }
    }
}

/// START: lift the suppression the shared consent service holds for this number, with the
/// account's ADMIN credential (the service allows a lift only for an admin; the operator
/// credential cannot). The check the service answered at the opt-out names the suppression event.
async fn report_start(
    db: &PgPool,
    tenant_id: Uuid,
    phone: &str,
    key: &str,
    msg_id: &str,
    captured_at: &str,
) -> String {
    let Some(check_client) =
        consent_layer::client_for_account(db, tenant_id, CredentialSlot::Operator).await
    else {
        return "not configured for this account".to_string();
    };
    let verdict = check_client.check_phone(phone, "marketing").await;
    let ids: Vec<String> = match &verdict {
        Verdict::Blocked {
            suppression_event_ids,
            ..
        } => suppression_event_ids.clone(),
        Verdict::Allowed { .. } => return "already allowed".to_string(),
        Verdict::Unavailable { why } => return format!("check unavailable: {why}"),
    };
    if ids.is_empty() {
        return "no active suppression on file".to_string();
    }
    let Some(admin) = consent_layer::client_for_account(db, tenant_id, CredentialSlot::Admin).await
    else {
        return "no admin credential for the lift".to_string();
    };
    let mut done = 0usize;
    for event_id in ids.iter().take(3) {
        let idempotency_key = format!("coreswift:sms:start:{tenant_id}:{key}:{msg_id}:{event_id}");
        match admin
            .record_lift(
                "phone",
                phone,
                Some("sms"),
                event_id,
                "person_reopted_in",
                ("person", "inbound_text"),
                &format!("provider_message:{msg_id}"),
                "The person texted START",
                msg_id,
                captured_at,
                &idempotency_key,
            )
            .await
        {
            Ok(_) => done += 1,
            Err(e) => {
                tracing::warn!(
                    tenant = %tenant_id,
                    suppression = %event_id,
                    "consent layer SMS start lift failed: {e}"
                );
                return format!("lift failed: {e}");
            }
        }
    }
    format!("lifted {done}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_keys_match_across_spellings() {
        assert_eq!(phone_key("+1 (305) 555-1234"), "3055551234");
        assert_eq!(phone_key("3055551234"), "3055551234");
        assert_eq!(phone_key("+13055551234"), "3055551234");
        assert_eq!(phone_key("+442071838750"), "442071838750");
    }

    #[test]
    fn keyword_classification_matches_the_service() {
        for s in [
            "STOP",
            " stop. ",
            "Quit",
            "END",
            "revoke",
            "Opt out",
            "opt-out",
            "CANCEL",
            "unsubscribe",
            "Please stop texting me",
            "don't text me again",
            "STOP!!! this is harassment",
            "remove me from your list",
        ] {
            assert_eq!(classify(s), Some(Keyword::Stop), "{s}");
        }
        for s in [
            "STOPALL",
            "StopAll",
            "Stop contacting me",
            "Do not contact me.",
        ] {
            assert_eq!(classify(s), Some(Keyword::StopAll), "{s}");
        }
        for s in ["START", "unstop"] {
            assert_eq!(classify(s), Some(Keyword::Start), "{s}");
        }
        assert_eq!(classify("HELP"), Some(Keyword::Help));
        for s in [
            "Can you start tomorrow?",
            "Cancel my 3pm appointment",
            "What time do you close?",
            "yes",
            "",
        ] {
            assert_eq!(classify(s), None, "{s}");
        }
    }
}
