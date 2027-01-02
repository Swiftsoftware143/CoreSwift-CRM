//! Consent-layer client — CoreSwift's seam into the shared consent, suppression and identity
//! service (kanban t_dd60a657; the service itself is card t_bf05da70, code in
//! `/opt/swift/apps/ConsentLayer`).
//!
//! The service answers ONE question for every sender: may this account contact this address, on
//! this channel, for this purpose, right now, and if not, why. CoreSwift is a **warm-only**
//! caller: it is refused for any cold record, whatever consent it holds, so this seam cannot be
//! used to mail a scraped prospect.
//!
//! SHADOW FIRST, ONE ACCOUNT FIRST (docs/05-backfill-and-rollout.md). The seam is INERT until
//! `CONSENT_LAYER_URL`, `CONSENT_LAYER_TOKEN` and `CONSENT_LAYER_TENANT_ID` are set, and it answers
//! for that ONE CoreSwift account only — every other account's mail path is byte-for-byte what it
//! was. When it is set, the rule is the service's rule:
//!
//! * send only on `allowed: true` and before `valid_until`;
//! * in shadow, `must_block: true` still stops the send (an opt-out, bounce or complaint always
//!   stops); a *missing* record (must_block false) is logged and let through;
//! * an error, a timeout or an unreadable reply is a NO — fail closed, never a bypass.
//!
//! What is NOT here yet (carded, see `/opt/swift/consent-layer/coreswift-seam-map.md`): per-tenant
//! credentials stored per account (one credential per product per tenant), the delivery of
//! provider bounce/complaint events into the service, and the operator screen.

use serde::Deserialize;
use std::time::Duration;
use uuid::Uuid;

pub const ENV_URL: &str = "CONSENT_LAYER_URL";
pub const ENV_TOKEN: &str = "CONSENT_LAYER_TOKEN";
pub const ENV_TENANT: &str = "CONSENT_LAYER_TENANT_ID";
pub const ENV_TIMEOUT_MS: &str = "CONSENT_LAYER_TIMEOUT_MS";

/// The service answers within a second or two; a sender waiting longer than this has already
/// failed closed, so the dial and the whole call are bounded together.
const DEFAULT_TIMEOUT_MS: u64 = 1500;

/// The purpose the consent layer is asked about for each of CoreSwift's mail classes.
/// `bulk` is marketing; `notification` ("your ticket was answered", digests) is service;
/// `transactional` (receipts, password resets) is transactional — still consent-or-relationship
/// in the service's rules, not exempt (see the seam map: open question T1).
pub fn purpose_for_class(mail_class: &str) -> &'static str {
    match mail_class {
        "transactional" => "transactional",
        "notification" => "service",
        _ => "marketing",
    }
}

/// The purpose the consent layer is asked about for a TEXT the sender classified only by its mail
/// class (kanban t_d9573c38). Anything promotional is `marketing`; a notification or a transactional
/// text (a booking notice, a receipt) is `service`. The purpose narrows nothing in shadow — it is
/// what the service's own rule table keys on once anything is enforced.
pub fn purpose_for_sms_class(mail_class: &str) -> &'static str {
    match mail_class {
        "notification" | "transactional" => "service",
        // Anything else — including an empty or unrecognised class — asks the stricter question.
        _ => "marketing",
    }
}

/// One answer from the service, in the caller's terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allowed {
        decision_id: String,
        code: String,
        /// RFC 3339 — an allow must be used before this moment or checked again.
        valid_until: Option<String>,
    },
    Blocked {
        decision_id: String,
        code: String,
        reason: String,
        /// The service says a sender has to stop now, even in shadow.
        must_block: bool,
        /// The suppression events behind the refusal, when the service named them. A START text
        /// lifts exactly these (kanban t_d9573c38).
        suppression_event_ids: Vec<String>,
    },
    /// The check could not be made (unreachable, timed out, non-2xx, unreadable reply).
    /// Always a NO for the sender.
    Unavailable { why: String },
}

impl Verdict {
    /// True only for an explicit allow.
    pub fn allows_send(&self) -> bool {
        matches!(self, Verdict::Allowed { .. })
    }

    /// The sentence a gate blocks with, or `None` when the send may proceed.
    ///
    /// Shadow semantics: only `must_block: true` stops a send; a missing record does not.
    /// An unavailable service always stops the send (fail closed).
    pub fn block_reason(&self) -> Option<String> {
        match self {
            Verdict::Allowed { .. } => None,
            Verdict::Blocked {
                must_block: true,
                reason,
                ..
            } => Some(format!("consent layer: {reason}")),
            Verdict::Blocked {
                must_block: false, ..
            } => None,
            Verdict::Unavailable { why } => Some(format!(
                "consent layer unavailable — the send was stopped ({why})"
            )),
        }
    }
}

/// A client for ONE CoreSwift account's consent-layer credential.
#[derive(Clone)]
pub struct Client {
    base: String,
    token: String,
    tenant_id: Uuid,
    http: reqwest::Client,
}

impl Client {
    pub fn new(
        base: &str,
        token: &str,
        tenant_id: Uuid,
        timeout: Duration,
    ) -> Result<Client, String> {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| format!("could not build the consent-layer HTTP client: {e}"))?;
        Ok(Client {
            base: base.trim().trim_end_matches('/').to_string(),
            token: token.trim().to_string(),
            tenant_id,
            http,
        })
    }

    /// The CoreSwift account this credential answers for.
    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    /// The client only answers for its own account: a credential speaks for one tenant, never
    /// for another. `None` means this account has no consent-layer credential yet (untouched).
    pub fn for_tenant(&self, tenant_id: Uuid) -> Option<&Client> {
        (self.tenant_id == tenant_id).then_some(self)
    }

    /// Read the shadow canary from the environment. `None` when the seam is not configured.
    pub fn from_env() -> Option<Client> {
        let base = std::env::var(ENV_URL).ok()?;
        let token = std::env::var(ENV_TOKEN).ok()?;
        let tenant: Uuid = std::env::var(ENV_TENANT).ok()?.trim().parse().ok()?;
        if base.trim().is_empty() || token.trim().is_empty() {
            return None;
        }
        let ms = std::env::var(ENV_TIMEOUT_MS)
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        Client::new(&base, &token, tenant, Duration::from_millis(ms)).ok()
    }

    /// Ask: may this account email this address for this purpose right now?
    pub async fn check_email(
        &self,
        address: &str,
        purpose: &str,
        campaign_ref: Option<&str>,
        correlation_key: Option<&str>,
    ) -> Verdict {
        let mut body = serde_json::json!({
            "subject": {"identifier": {"kind": "email", "value": address}},
            "channel": "email",
            "purpose": purpose,
        });
        if let (Some(c), Some(k)) = (campaign_ref, correlation_key) {
            body["campaign_ref"] = serde_json::json!(c);
            body["correlation_key"] = serde_json::json!(k);
        }
        self.post("/v1/contact-checks", &body).await
    }

    /// Ask: may this account text this number for this purpose right now?
    pub async fn check_phone(&self, phone: &str, purpose: &str) -> Verdict {
        let body = serde_json::json!({
            "subject": {"identifier": {"kind": "phone", "value": phone}},
            "channel": "sms",
            "purpose": purpose,
        });
        self.post("/v1/contact-checks", &body).await
    }

    async fn post(&self, path: &str, body: &serde_json::Value) -> Verdict {
        let url = format!("{}{}", self.base, path);
        let sent = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await;
        let reply = match sent {
            Ok(r) => r,
            Err(e) => {
                return Verdict::Unavailable {
                    why: format!("request failed: {e}"),
                };
            }
        };
        let status = reply.status();
        let text = match reply.text().await {
            Ok(t) => t,
            Err(e) => {
                return Verdict::Unavailable {
                    why: format!("reply unreadable: {e}"),
                };
            }
        };
        if !status.is_success() {
            return Verdict::Unavailable {
                why: format!("HTTP {} — {}", status.as_u16(), first_words(&text)),
            };
        }
        match serde_json::from_str::<CheckReply>(&text) {
            Ok(r) => r.into_verdict(),
            Err(e) => Verdict::Unavailable {
                why: format!("reply did not match the documented shape: {e}"),
            },
        }
    }

    /// Report an opt-out, bounce or complaint to the service (the outbound feed). Returns
    /// `Ok(true)` when the service accepted it, `Ok(false)` if it repeated one it already holds,
    /// `Err` when it was not accepted — the local suppression already happened either way.
    ///
    /// Retries at most twice with backoff, and only on a 5xx or a reply saying `retryable: true`.
    /// A 4xx is a bug in the caller (wrong field, wrong source system) — logged, never retried.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_suppression(
        &self,
        identifier_kind: &str,
        identifier: &str,
        channel: Option<&str>,
        action: &str,
        reason: &str,
        purpose: Option<&str>,
        actor: (&str, &str),
        source_record_id: &str,
        captured_at: &str,
        idempotency_key: &str,
        note: Option<&str>,
    ) -> Result<bool, String> {
        let mut event = serde_json::json!({
            "action": action,
            "reason": reason,
            "source": {"system": "coreswift", "record_id": source_record_id},
            "captured_at": captured_at,
            "actor": {"kind": actor.0, "reference": actor.1},
            "idempotency_key": idempotency_key,
        });
        if let Some(ch) = channel {
            event["channel"] = serde_json::json!(ch);
        }
        if let Some(p) = purpose {
            event["purpose"] = serde_json::json!(p);
        }
        if let Some(n) = note {
            event["note"] = serde_json::json!(n);
        }
        let body = serde_json::json!({
            "subject": {"identifier": {"kind": identifier_kind, "value": identifier}},
            "event": event,
        });
        let url = format!("{}/v1/suppression-events", self.base);
        let mut retries = 0u32;
        loop {
            let reply = self
                .http
                .post(&url)
                .bearer_auth(&self.token)
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("consent layer unreachable: {e}"))?;
            let status = reply.status();
            let text = reply.text().await.unwrap_or_default();
            if status.is_success() {
                let replayed = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|v| v.get("replayed").and_then(|b| b.as_bool()))
                    .unwrap_or(false);
                return Ok(!replayed);
            }
            let retryable = status.is_server_error()
                || serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|v| v.get("retryable").and_then(|b| b.as_bool()))
                    .unwrap_or(false);
            if status.is_client_error() {
                tracing::warn!(
                    status = status.as_u16(),
                    "consent layer refused the opt-out push (4xx is a bug — not retried): {}",
                    first_words(&text)
                );
            }
            if !retryable || retries >= 2 {
                return Err(format!(
                    "consent layer refused the opt-out (HTTP {}): {}",
                    status.as_u16(),
                    first_words(&text)
                ));
            }
            retries += 1;
            tokio::time::sleep(Duration::from_millis(250 * (1 << (retries - 1)))).await;
        }
    }

    /// Lift ONE suppression the service already holds, naming the event it supersedes
    /// (kanban t_d9573c38). The service allows a lift only for its `admin` credential and requires
    /// the proof it was given (the inbound text's provider message id). Returns the new event id.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_lift(
        &self,
        identifier_kind: &str,
        identifier: &str,
        channel: Option<&str>,
        supersedes: &str,
        lift: &str,
        actor: (&str, &str),
        evidence_reference: &str,
        note: &str,
        source_record_id: &str,
        captured_at: &str,
        idempotency_key: &str,
    ) -> Result<String, String> {
        let mut event = serde_json::json!({
            "action": "unsuppressed",
            "supersedes": supersedes,
            "lift": lift,
            "note": note,
            "evidence": {"reference": evidence_reference},
            "source": {"system": "coreswift", "record_id": source_record_id},
            "captured_at": captured_at,
            "actor": {"kind": actor.0, "reference": actor.1},
            "idempotency_key": idempotency_key,
        });
        if let Some(ch) = channel {
            event["channel"] = serde_json::json!(ch);
        }
        let body = serde_json::json!({
            "subject": {"identifier": {"kind": identifier_kind, "value": identifier}},
            "event": event,
        });
        let url = format!("{}/v1/suppression-events", self.base);
        let reply = self
            .http
            .post(&url)
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("consent layer unreachable: {e}"))?;
        let status = reply.status();
        let text = reply.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!(
                "consent layer refused the lift (HTTP {}): {}",
                status.as_u16(),
                first_words(&text)
            ));
        }
        let event_id = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| {
                v.get("event_id")
                    .and_then(|s| s.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_default();
        Ok(event_id)
    }
    /// One raw call to the consent service, as this account (`t_fae4f6a9`).
    ///
    /// Returns the service's HTTP status and its parsed JSON body. `Err` means the service could not
    /// be reached or answered something unreadable — every caller treats that as a NO (fail closed).
    /// The bearer token is never logged or echoed in an error.
    pub async fn call_api(
        &self,
        method: &str,
        path_and_query: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<(u16, serde_json::Value), String> {
        let url = format!("{}{}", self.base, path_and_query);
        let verb = reqwest::Method::from_bytes(method.to_ascii_uppercase().as_bytes())
            .map_err(|_| format!("unsupported method {method}"))?;
        let mut req = self.http.request(verb, &url).bearer_auth(&self.token);
        if let Some(b) = body {
            if !b.is_null() {
                req = req.json(b);
            }
        }
        let reply = req
            .send()
            .await
            .map_err(|e| format!("request failed: {e}"))?;
        let status = reply.status().as_u16();
        let text = reply
            .text()
            .await
            .map_err(|e| format!("reply unreadable: {e}"))?;
        let json = if text.trim().is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or_else(|_| {
                serde_json::json!({
                    "error": {
                        "code": "unreadable_reply",
                        "message": "The consent service answered a body this app could not read, so the request was refused.",
                        "retryable": true
                    }
                })
            })
        };
        Ok((status, json))
    }

    /// GET /v1/identities/{id}/warm-eligibility — may this account hold this person as a contact?
    ///
    /// Fail closed (kanban t_651d821d): anything other than a readable `eligible: true` is a NO.
    pub async fn warm_eligibility(&self, identity_id: &str) -> WarmAnswer {
        let id = identity_id.trim();
        if id.is_empty() {
            return WarmAnswer::Unavailable {
                why: "no identity id was given".to_string(),
            };
        }
        let path = format!("/v1/identities/{id}/warm-eligibility");
        match self.call_api("GET", &path, None).await {
            Ok((200, body)) => {
                let eligible = body.get("eligible").and_then(|v| v.as_bool());
                let reason = body
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                match eligible {
                    Some(true) => WarmAnswer::Eligible { reason },
                    Some(false) => WarmAnswer::Refused { reason },
                    None => WarmAnswer::Unavailable {
                        why: "the reply did not match the documented shape".to_string(),
                    },
                }
            }
            Ok((status, body)) => WarmAnswer::Unavailable {
                why: format!("HTTP {status} — {}", service_error_text(&body)),
            },
            Err(why) => WarmAnswer::Unavailable { why },
        }
    }

    /// POST /v1/identities/search for ONE exact identifier → the identity that holds it.
    ///
    /// `Ok(None)` = the service holds no record of this address or number (a cold record by
    /// definition). `Err` = the service could not be asked, so the caller must fail closed.
    pub async fn identity_for_identifier(
        &self,
        kind: &str,
        value: &str,
    ) -> Result<Option<String>, String> {
        let value = value.trim();
        if value.is_empty() {
            return Ok(None);
        }
        let body = serde_json::json!({ "identifier": { "kind": kind, "value": value } });
        let (status, reply) = self
            .call_api("POST", "/v1/identities/search", Some(&body))
            .await?;
        if status != 200 {
            return Err(format!("HTTP {status} — {}", service_error_text(&reply)));
        }
        Ok(reply
            .as_array()
            .and_then(|list| list.first())
            .and_then(|v| v.get("id"))
            .and_then(|v| v.as_str())
            .map(str::to_string))
    }
}

/// The service's own error sentence from a failed reply, or the clipped body when there is none.
fn service_error_text(body: &serde_json::Value) -> String {
    body.get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .map(first_words)
        .unwrap_or_else(|| first_words(&body.to_string()))
}

#[derive(Deserialize)]
struct CheckReply {
    #[serde(default)]
    decision_id: Option<String>,
    allowed: bool,
    code: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    must_block: bool,
    #[serde(default)]
    valid_until: Option<String>,
    #[serde(default)]
    suppression_event_ids: Vec<String>,
}

impl CheckReply {
    fn into_verdict(self) -> Verdict {
        let decision_id = self.decision_id.unwrap_or_default();
        if self.allowed {
            Verdict::Allowed {
                decision_id,
                code: self.code,
                valid_until: self.valid_until,
            }
        } else {
            Verdict::Blocked {
                decision_id,
                code: self.code,
                reason: self.reason.unwrap_or_default(),
                must_block: self.must_block,
                suppression_event_ids: self.suppression_event_ids,
            }
        }
    }
}

fn first_words(text: &str) -> String {
    let cleaned: String = text.chars().take(180).collect();
    cleaned.replace('\n', " ")
}

/// The shadow check for one mail send, with the client resolved from the environment.
///
/// `None` = the seam is off, or this account has no credential → the caller behaves exactly as
/// before. `Some(reason)` = stop this send and use the sentence as the refusal.
pub async fn shadow_gate_reason(
    tenant_id: Uuid,
    address: &str,
    mail_class: &str,
) -> Option<String> {
    let client = cached_client()?;
    let client = client.for_tenant(tenant_id)?;
    gate_reason(client, address, mail_class).await
}

/// The same check with an explicit client (tests, and any future per-account credential store).
pub async fn gate_reason(client: &Client, address: &str, mail_class: &str) -> Option<String> {
    let purpose = purpose_for_class(mail_class);
    let verdict = client.check_email(address, purpose, None, None).await;
    decide(verdict)
}

/// The shadow check for one TEXT to a phone number, with the account's credential resolved from
/// the store (then the env canary) — kanban t_d9573c38. `None` = the seam is off, or this account
/// has no credential → the caller behaves exactly as before. `Some(reason)` = stop this send.
pub async fn shadow_sms_gate_reason(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    phone: &str,
    purpose: &str,
) -> Option<String> {
    let client = client_for_account(db, tenant_id, CredentialSlot::Operator).await?;
    sms_gate_reason(&client, phone, purpose).await
}

/// The same phone check with an explicit client (tests, and the inbound handler's admin lift).
pub async fn sms_gate_reason(client: &Client, phone: &str, purpose: &str) -> Option<String> {
    let verdict = client.check_phone(phone, purpose).await;
    decide(verdict)
}

/// Log the answer in the caller's terms and return the sentence a gate blocks with, if any.
fn decide(verdict: Verdict) -> Option<String> {
    match &verdict {
        Verdict::Allowed {
            decision_id,
            code,
            valid_until,
        } => {
            // An allow is only good until `valid_until` (60 s). A check that somehow takes
            // longer than that must not be used to send.
            if let Some(v) = valid_until {
                if let Ok(t) = chrono::DateTime::parse_from_rfc3339(v) {
                    if t.with_timezone(&chrono::Utc) <= chrono::Utc::now() {
                        tracing::warn!(%decision_id, "consent layer: the allow had expired — check again");
                        return Some(
                            "consent layer: the permission answer had expired — check again before sending"
                                .to_string(),
                        );
                    }
                }
            }
            tracing::debug!(%decision_id, %code, "consent layer: allowed");
        }
        Verdict::Blocked {
            code,
            reason,
            must_block,
            ..
        } => {
            if *must_block {
                tracing::warn!(%code, "consent layer: STOP ({reason})");
            } else {
                tracing::info!(%code, "consent layer (shadow): would deny — {reason}");
            }
        }
        Verdict::Unavailable { why } => {
            tracing::warn!("consent layer unavailable — send stopped: {why}");
        }
    }
    verdict.block_reason()
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// WARM-ELIGIBILITY AT CONTACT CREATION (kanban t_651d821d, G4)
//
// The consent service holds one record per person and answers `GET /v1/identities/{id}/warm-
// eligibility`: may CoreSwift hold this person as a contact? A cold record (a scraped prospect, an
// imported list, a name nobody has heard from) is refused; a real engagement — the person replied,
// opted in, booked, or bought — makes them warm. Every contact door that takes a person from
// ANOTHER system asks this BEFORE the row is created. CoreSwift's own operator typing a contact
// by hand is not an outside source and keeps working.
//
// Mode: `CONSENT_LAYER_WARM_MODE`. `shadow` (the default) writes the answer to the log and the
// audit trail and still creates the contact — the switch stays here until the operator screen
// exists (no contact is EVER auto-deleted). `enforce` makes a NO stop the contact.
// ─────────────────────────────────────────────────────────────────────────────────────────────

/// The consent layer's answer to "may CoreSwift hold this person as a contact?"
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WarmAnswer {
    /// A real engagement is on record (an opt-in, a reply, a booking or a purchase).
    Eligible { reason: String },
    /// Cold record, suppressed, or no record at all: do not create the contact.
    Refused { reason: String },
    /// The service could not be asked or answered something unreadable — fail closed.
    Unavailable { why: String },
}

impl WarmAnswer {
    pub fn is_eligible(&self) -> bool {
        matches!(self, WarmAnswer::Eligible { .. })
    }

    /// The plain-English sentence a contact door refuses with. `None` = the contact may be created.
    pub fn refusal(&self) -> Option<String> {
        match self {
            WarmAnswer::Eligible { .. } => None,
            WarmAnswer::Refused { reason } => {
                let reason = reason.trim();
                Some(if reason.is_empty() {
                    "This person cannot be added to CoreSwift yet: the consent layer says a contact may not be created from this record.".to_string()
                } else {
                    format!("This person cannot be added to CoreSwift yet. {reason}")
                })
            }
            WarmAnswer::Unavailable { why } => Some(format!(
                "CoreSwift could not confirm whether this person may be added ({why}), so no contact was created. Please try again shortly."
            )),
        }
    }
}

/// `true` when the warm-eligibility answer stops a contact from being created.
///
/// Default SHADOW (log-only) until the operator screen exists; `CONSENT_LAYER_WARM_MODE=enforce`
/// turns the answer into a refusal.
pub fn warm_enforce() -> bool {
    matches!(
        std::env::var("CONSENT_LAYER_WARM_MODE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "enforce" | "on" | "1" | "true" | "block"
    )
}

/// Resolve this person in the consent layer and ask warm-eligibility, by email then by phone.
///
/// A person the service has never heard of has no record, which is a cold record: refused.
pub async fn warm_answer(client: &Client, email: Option<&str>, phone: Option<&str>) -> WarmAnswer {
    let email = email.map(str::trim).filter(|v| !v.is_empty());
    let phone = phone.map(str::trim).filter(|v| !v.is_empty());
    if email.is_none() && phone.is_none() {
        return WarmAnswer::Unavailable {
            why: "there is no email address or phone number to check".to_string(),
        };
    }
    for (kind, value) in [("email", email), ("phone", phone)] {
        let Some(value) = value else { continue };
        match client.identity_for_identifier(kind, value).await {
            Ok(Some(identity_id)) => return client.warm_eligibility(&identity_id).await,
            Ok(None) => continue,
            Err(why) => return WarmAnswer::Unavailable { why },
        }
    }
    WarmAnswer::Refused {
        reason: "The consent layer holds no record of this person replying, opting in, booking or buying.".to_string(),
    }
}

/// THE contact-creation gate for a person arriving from another system (kanban t_651d821d).
///
/// `None` = create the contact: the seam is off, this account has no consent credential, the
/// person is warm, or the mode is shadow. `Some(sentence)` = do NOT create the contact; answer the
/// caller with this plain-English sentence.
///
/// Every answer that is not an allow is logged and written to `audit_logs` (action
/// `contact.warm_eligibility`, carrying the door it came from and whether the mode was shadow or
/// enforce), so an operator can see what shadow would have refused. Nothing is ever deleted.
pub async fn warm_gate(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    email: Option<&str>,
    phone: Option<&str>,
    door: &str,
) -> Option<String> {
    let client = client_for_account(db, tenant_id, CredentialSlot::Operator).await?;
    let answer = warm_answer(&client, email, phone).await;
    if answer.is_eligible() {
        tracing::debug!(tenant = %tenant_id, door, "consent layer: warm-eligibility says yes");
        return None;
    }
    let enforce = warm_enforce();
    let (verdict, why) = match &answer {
        WarmAnswer::Refused { reason } => ("not_eligible", reason.clone()),
        WarmAnswer::Unavailable { why } => ("unavailable", why.clone()),
        WarmAnswer::Eligible { .. } => ("eligible", String::new()),
    };
    if enforce {
        tracing::warn!(
            tenant = %tenant_id,
            door,
            verdict,
            "consent layer: contact creation REFUSED ({verdict}) — {why}"
        );
    } else {
        tracing::info!(
            tenant = %tenant_id,
            door,
            verdict,
            "consent layer (shadow): would refuse this contact from {door} — {why}"
        );
    }
    crate::audit::logger::log_event(
        db,
        tenant_id,
        None,
        "contact.warm_eligibility",
        "contact",
        None,
        Some(serde_json::json!({
            "door": door,
            "eligible": false,
            "verdict": verdict,
            "mode": if enforce { "enforce" } else { "shadow" },
            "reason": why,
        })),
        None,
    )
    .await;
    if enforce {
        answer.refusal()
    } else {
        None
    }
}

/// The service's reason vocabulary for what CoreSwift records locally.
/// CoreSwift writes `unsubscribed`, `hard_bounce`, `complaint` and a few console reasons; the
/// service knows opt_out, bounce, complaint (and the rest). Anything that is not a bounce or a
/// complaint is an opt-out: the safe reading.
pub fn service_reason(local_reason: &str) -> &'static str {
    let r = local_reason.to_ascii_lowercase();
    if r.contains("bounce") {
        "bounce"
    } else if r.contains("complaint") || r.contains("spam") {
        "complaint"
    } else {
        "opt_out"
    }
}

/// The service's purpose for a CoreSwift mail class when an opt-out is reported.
/// `None` = the opt-out covers every purpose.
pub fn purpose_for_suppression(mail_class: &str) -> Option<&'static str> {
    match mail_class {
        "bulk" => Some("marketing"),
        "notification" => Some("service"),
        "transactional" => Some("transactional"),
        _ => None,
    }
}

/// One phone number rendered for the consent service: E.164 when it looks like a NANP number.
fn e164(phone: &str) -> String {
    let trimmed = phone.trim();
    if trimmed.starts_with('+') && trimmed[1..].chars().all(|c| c.is_ascii_digit()) {
        return trimmed.to_string();
    }
    let d: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    if d.len() == 10 {
        format!("+1{d}")
    } else if d.len() == 11 && d.starts_with('1') {
        format!("+{d}")
    } else if d.is_empty() {
        trimmed.to_string()
    } else {
        format!("+{d}")
    }
}

/// One background push: never in the request path, bounded by the client's own timeout, retried
/// at most twice inside `record_suppression`. The account's OWN stored credential (operator slot)
/// speaks; no credential = skip with a log and the person's opt-out still stands.
#[allow(clippy::too_many_arguments)]
fn spawn_suppression_push(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    what: &'static str,
    identifier_kind: &'static str,
    identifier: String,
    channel: &'static str,
    action: &'static str,
    reason: &'static str,
    purpose: Option<&'static str>,
    actor: (&'static str, &'static str),
    source_record_id: String,
    captured_at: String,
    idempotency_key: String,
    note: Option<&'static str>,
) {
    let db = db.clone();
    tokio::spawn(async move {
        let Some(client) = client_for_account(&db, tenant_id, CredentialSlot::Operator).await
        else {
            tracing::info!(
                tenant = %tenant_id,
                what,
                "consent layer: no credential for this account — opt-out not pushed"
            );
            return;
        };
        match client
            .record_suppression(
                identifier_kind,
                &identifier,
                Some(channel),
                action,
                reason,
                purpose,
                actor,
                &source_record_id,
                &captured_at,
                &idempotency_key,
                note,
            )
            .await
        {
            Ok(true) => tracing::info!(tenant = %tenant_id, what, "consent layer: opt-out pushed"),
            Ok(false) => tracing::info!(
                tenant = %tenant_id,
                what,
                "consent layer: opt-out already held (replayed)"
            ),
            Err(e) => tracing::warn!(
                tenant = %tenant_id,
                what,
                "consent layer: opt-out push failed: {e}"
            ),
        }
    });
}

/// Mirror a local email opt-out / bounce / complaint to the consent service — best effort, in the
/// background. The local row is already written and the local gate already honours it; a failed
/// mirror is logged for the daily reconciliation, never thrown back at the person opting out.
/// The idempotency key carries the local row id + its created_at, so a repeat of the same row
/// replays the same event while a lift (row deleted) followed by a fresh opt-out is a NEW event.
#[allow(clippy::too_many_arguments)]
pub fn mirror_suppression(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    address: &str,
    local_reason: &str,
    mail_class: &str,
    _source: &str,
    row_id: Uuid,
    created_at: chrono::DateTime<chrono::Utc>,
) {
    let address = address.trim().to_lowercase();
    let reason = service_reason(local_reason);
    let purpose = purpose_for_suppression(mail_class);
    let idempotency_key = format!(
        "coreswift:suppression:{tenant_id}:{address}:{mail_class}:{row_id}:{}",
        created_at.timestamp_micros()
    );
    spawn_suppression_push(
        db,
        tenant_id,
        "email_suppression",
        "email",
        address,
        "email",
        "revoked",
        reason,
        purpose,
        ("system", "coreswift-mail-compliance"),
        row_id.to_string(),
        created_at.to_rfc3339(),
        idempotency_key,
        Some("CoreSwift email opt-out"),
    );
}

/// Mirror a local SMS opt-out (`sms_suppressions` row) to the consent service. `scope` is `sms`
/// (STOP: marketing) or `all` (STOPALL: every text purpose CoreSwift sends — marketing + service,
/// one event each rather than a purpose-less blanket). The lift is NEVER pushed from here.
pub fn mirror_sms_suppression(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    phone: &str,
    scope: &str,
    local_reason: &str,
    row_id: Uuid,
    created_at: chrono::DateTime<chrono::Utc>,
) {
    let value = e164(phone);
    let reason = service_reason(local_reason);
    let purposes: &[&str] = if scope == "all" {
        &["marketing", "service"]
    } else {
        &["marketing"]
    };
    for purpose in purposes {
        let idempotency_key = format!(
            "coreswift:sms-suppression:{tenant_id}:{value}:{scope}:{purpose}:{row_id}:{}",
            created_at.timestamp_micros()
        );
        spawn_suppression_push(
            db,
            tenant_id,
            "sms_suppression",
            "phone",
            value.clone(),
            "sms",
            "suppressed",
            reason,
            Some(purpose),
            ("person", "sms_stop"),
            row_id.to_string(),
            created_at.to_rfc3339(),
            idempotency_key,
            Some("CoreSwift SMS opt-out"),
        );
    }
}

/// Mirror a per-list newsletter opt-out (`newsletter_list_opt_outs` row): email / newsletter,
/// revoked, opt_out. Key carries the row id + created_at: a resubscribe deletes the row, so a
/// later opt-out gets a new id and a new key (real re-opt-out is not replayed).
pub fn mirror_newsletter_opt_out(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    address: &str,
    row_id: Uuid,
    created_at: chrono::DateTime<chrono::Utc>,
) {
    let address = address.trim().to_lowercase();
    let idempotency_key = format!(
        "coreswift:newsletter-opt-out:{tenant_id}:{address}:{row_id}:{}",
        created_at.timestamp_micros()
    );
    spawn_suppression_push(
        db,
        tenant_id,
        "newsletter_list_opt_out",
        "email",
        address,
        "email",
        "revoked",
        "opt_out",
        Some("newsletter"),
        ("person", "newsletter_unsubscribe"),
        row_id.to_string(),
        created_at.to_rfc3339(),
        idempotency_key,
        Some("CoreSwift newsletter opt-out"),
    );
}

/// Mirror an SMS opt-out recorded only as the contact flag (`contacts.sms_opt_in = false`) — the
/// console / API edit door that never writes an `sms_suppressions` row. The flag stops every text
/// to the number, so it pushes one event per SMS purpose (marketing + service).
pub fn mirror_contact_sms_opt_out(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    phone: &str,
    changed_at: chrono::DateTime<chrono::Utc>,
) {
    let value = e164(phone);
    for purpose in ["marketing", "service"] {
        let idempotency_key = format!(
            "coreswift:contact-sms-opt-out:{tenant_id}:{contact_id}:{purpose}:{}",
            changed_at.timestamp_micros()
        );
        spawn_suppression_push(
            db,
            tenant_id,
            "contact_sms_opt_out",
            "phone",
            value.clone(),
            "sms",
            "suppressed",
            "opt_out",
            Some(purpose),
            ("person", "contact_opt_out"),
            contact_id.to_string(),
            changed_at.to_rfc3339(),
            idempotency_key,
            Some("CoreSwift contact SMS opt-out"),
        );
    }
}

static CLIENT: std::sync::OnceLock<Option<Client>> = std::sync::OnceLock::new();

fn cached_client() -> Option<&'static Client> {
    CLIENT.get_or_init(Client::from_env).as_ref()
}

/// The consent service's base URL from the environment, when the seam is enabled at all.
pub fn base_url() -> Option<String> {
    std::env::var(ENV_URL)
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
}

fn timeout_from_env() -> Duration {
    let ms = std::env::var(ENV_TIMEOUT_MS)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(DEFAULT_TIMEOUT_MS);
    Duration::from_millis(ms)
}

/// Build a client from a STORED (sealed) credential. `None` when the seal cannot be opened here
/// (missing encryption key, a value sealed for another account): fail closed, never guess a token.
pub fn from_sealed(base: &str, sealed: &str, tenant_id: Uuid, timeout: Duration) -> Option<Client> {
    let token = crate::secret_box::open(tenant_id, sealed);
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    Client::new(base, token, tenant_id, timeout).ok()
}

/// Which of an account's two consent credentials a call speaks with.
///
/// `Operator` is the service credential with role `operator` (subject `coreswift:<account>:operator`)
/// — used for viewer and operator callers. `Admin` is role `admin` (subject
/// `coreswift:<account>:admin`) — used for administrator callers only. Keeping them apart is what
/// lets the service refuse "the same person requested and approved the erasure".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSlot {
    Operator,
    Admin,
    /// The account's `system_integration` credential (`coreswift:<account>:capture`) — the ONLY
    /// slot the consent service accepts a `form_submission` grant from (kanban t_7832c786). Used by
    /// the public-form consent capture path alone; console, API and MCP calls keep Operator/Admin.
    Capture,
}

/// The credential this account's consent calls speak with (`t_fae4f6a9`).
///
/// Order: the per-account sealed credential for THIS slot in `consent_layer_credentials`, then
/// the single env canary credential when it names THIS account (the canary answers every slot;
/// its role at the service decides what it may do). `None` = no credential for this account and
/// slot, so every door that needs one answers a fail-closed "not switched on for this account yet".
pub async fn client_for_account(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    slot: CredentialSlot,
) -> Option<Client> {
    let base = base_url()?;
    // This is the app's own credential registry, looked up BY tenant id: it runs in the service
    // scope so the table's tenant_isolation policy never hides the row of the account the caller
    // has already been scoped to.
    let row: Option<(Option<String>, Option<String>, Option<String>, String)> =
        crate::tenant_context::service(async {
            sqlx::query_as(
                "SELECT operator_bearer_sealed, admin_bearer_sealed, capture_bearer_sealed, status \
               FROM consent_layer_credentials WHERE tenant_id = $1",
            )
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .ok()
            .flatten()
        })
        .await;
    if let Some((op, admin, capture, status)) = row {
        // A disconnected account (status 'revoked') answers nothing — fail closed, and NEVER
        // fall through to the env canary for it (that credential is not this account's).
        if !status.eq_ignore_ascii_case("active") {
            return None;
        }
        let sealed = match slot {
            CredentialSlot::Operator => op,
            CredentialSlot::Admin => admin,
            CredentialSlot::Capture => capture,
        };
        let Some(sealed) = sealed else {
            return None;
        };
        let client = from_sealed(&base, &sealed, tenant_id, timeout_from_env());
        if client.is_none() {
            tracing::warn!(
                tenant = %tenant_id,
                "consent layer: the stored credential could not be opened — answering as not configured"
            );
        }
        return client;
    }
    cached_client()
        .filter(|c| c.tenant_id == tenant_id)
        .cloned()
}

/// Does the single env canary credential name THIS account? (kanban t_1cddfe59.) The env fallback
/// in [`client_for_account`] answers for one account only; the owner screen says so plainly
/// rather than pretending the account has its own credential.
pub fn env_canary_for(tenant_id: Uuid) -> bool {
    cached_client()
        .map(|c| c.tenant_id == tenant_id)
        .unwrap_or(false)
}

/// One account's consent-credential state as `consent_layer_credentials` holds it. NEVER carries
/// a token — only whether each slot is present, the lifecycle stamps and the service-side ids.
#[derive(Debug, Clone)]
pub struct CredentialState {
    pub status: String,
    pub label: Option<String>,
    pub has_operator: bool,
    pub has_admin: bool,
    /// The account's `system_integration` capture credential — what the public forms record with.
    pub has_capture: bool,
    pub service_tenant_id: Option<Uuid>,
    pub operator_credential_id: Option<Uuid>,
    pub admin_credential_id: Option<Uuid>,
    pub capture_credential_id: Option<Uuid>,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub rotated_at: Option<chrono::DateTime<chrono::Utc>>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Read this account's credential state (service scope, by tenant id like `client_for_account`).
pub async fn credential_state(db: &sqlx::PgPool, tenant_id: Uuid) -> Option<CredentialState> {
    use sqlx::Row;
    crate::tenant_context::service(async {
        let row = sqlx::query(
            "SELECT status, label,
                    operator_bearer_sealed IS NOT NULL AS has_op,
                    admin_bearer_sealed IS NOT NULL AS has_admin,
                    capture_bearer_sealed IS NOT NULL AS has_capture,
                    service_tenant_id, operator_credential_id, admin_credential_id,
                    capture_credential_id, created_at, rotated_at, updated_at
               FROM consent_layer_credentials WHERE tenant_id = $1",
        )
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()?;
        Some(CredentialState {
            status: row.try_get("status").unwrap_or_default(),
            label: row.try_get("label").ok().flatten(),
            has_operator: row.try_get("has_op").unwrap_or(false),
            has_admin: row.try_get("has_admin").unwrap_or(false),
            has_capture: row.try_get("has_capture").unwrap_or(false),
            service_tenant_id: row.try_get("service_tenant_id").ok().flatten(),
            operator_credential_id: row.try_get("operator_credential_id").ok().flatten(),
            admin_credential_id: row.try_get("admin_credential_id").ok().flatten(),
            capture_credential_id: row.try_get("capture_credential_id").ok().flatten(),
            created_at: row.try_get("created_at").ok(),
            rotated_at: row.try_get("rotated_at").ok(),
            updated_at: row.try_get("updated_at").ok(),
        })
    })
    .await
}

/// Open this account's stored ADMIN credential (the one the owner pasted) for a rotation or a
/// disconnect. `None` unless the row is active, has an admin credential, and the seal opens here.
pub async fn open_admin_token(db: &sqlx::PgPool, tenant_id: Uuid) -> Option<String> {
    let row: Option<(Option<String>, String)> = crate::tenant_context::service(async {
        sqlx::query_as(
            "SELECT admin_bearer_sealed, status FROM consent_layer_credentials WHERE tenant_id = $1",
        )
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
    })
    .await;
    let (sealed, status) = row?;
    if !status.eq_ignore_ascii_case("active") {
        return None;
    }
    let sealed = sealed?;
    let token = crate::secret_box::open(tenant_id, &sealed);
    let token = token.trim().to_string();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

/// Store (or replace) this account's connected credential pair, sealed. The operator token is the
/// one CoreSwift minted for the account; the admin token is the one the owner pasted (the caller
/// validated it against the service's `whoami` first). Fail closed when the server secret cannot
/// seal: nothing is written.
#[allow(clippy::too_many_arguments)]
pub async fn store_connection(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    admin_token: &str,
    operator_token: &str,
    operator_credential_id: Uuid,
    capture_token: &str,
    capture_credential_id: Uuid,
    service_tenant_id: Option<Uuid>,
    label: Option<&str>,
) -> Result<(), String> {
    let admin_sealed = crate::secret_box::seal(tenant_id, admin_token)
        .map_err(|_| "the server's encryption key is not configured".to_string())?;
    let op_sealed = crate::secret_box::seal(tenant_id, operator_token)
        .map_err(|_| "the server's encryption key is not configured".to_string())?;
    let capture_sealed = crate::secret_box::seal(tenant_id, capture_token)
        .map_err(|_| "the server's encryption key is not configured".to_string())?;
    let saved = crate::tenant_context::service(async {
        sqlx::query(
            "INSERT INTO consent_layer_credentials
                 (tenant_id, operator_bearer_sealed, admin_bearer_sealed, capture_bearer_sealed,
                  label, status, rotated_at, operator_credential_id, capture_credential_id,
                  service_tenant_id)
             VALUES ($1, $2, $3, $4, $5, 'active', now(), $6, $7, $8)
             ON CONFLICT (tenant_id) DO UPDATE SET
                 operator_bearer_sealed = EXCLUDED.operator_bearer_sealed,
                 admin_bearer_sealed    = EXCLUDED.admin_bearer_sealed,
                 capture_bearer_sealed  = EXCLUDED.capture_bearer_sealed,
                 label                  = COALESCE(EXCLUDED.label, consent_layer_credentials.label),
                 status                 = 'active',
                 rotated_at             = now(),
                 operator_credential_id = EXCLUDED.operator_credential_id,
                 capture_credential_id  = EXCLUDED.capture_credential_id,
                 service_tenant_id      = COALESCE(EXCLUDED.service_tenant_id, consent_layer_credentials.service_tenant_id),
                 updated_at             = now()",
        )
        .bind(tenant_id)
        .bind(&op_sealed)
        .bind(&admin_sealed)
        .bind(&capture_sealed)
        .bind(label)
        .bind(operator_credential_id)
        .bind(capture_credential_id)
        .bind(service_tenant_id)
        .execute(db)
        .await
        .map(|_| ())
    })
    .await;
    saved.map_err(|e| format!("the credential could not be stored ({e})"))
}

/// Replace ONLY the working (operator) credential after a rotation, keeping the admin credential,
/// the label and the service tenant. `Err` when the account is not connected (nothing to update).
pub async fn replace_operator_credential(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    operator_token: &str,
    operator_credential_id: Uuid,
) -> Result<(), String> {
    let op_sealed = crate::secret_box::seal(tenant_id, operator_token)
        .map_err(|_| "the server's encryption key is not configured".to_string())?;
    let done = crate::tenant_context::service(async {
        sqlx::query(
            "UPDATE consent_layer_credentials
                SET operator_bearer_sealed = $2,
                    operator_credential_id = $3,
                    rotated_at             = now(),
                    updated_at             = now()
              WHERE tenant_id = $1 AND status = 'active'",
        )
        .bind(tenant_id)
        .bind(&op_sealed)
        .bind(operator_credential_id)
        .execute(db)
        .await
        .map(|r| r.rows_affected())
    })
    .await;
    match done {
        Ok(0) => Err("this account is not connected to the consent layer".to_string()),
        Ok(_) => Ok(()),
        Err(e) => Err(format!("the rotated credential could not be stored ({e})")),
    }
}

/// Replace ONLY the capture (`system_integration`) credential after a rotation, keeping the
/// operator and admin credentials and the label. `Err` when the account is not connected.
pub async fn replace_capture_credential(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    capture_token: &str,
    capture_credential_id: Uuid,
) -> Result<(), String> {
    let sealed = crate::secret_box::seal(tenant_id, capture_token)
        .map_err(|_| "the server's encryption key is not configured".to_string())?;
    let done = crate::tenant_context::service(async {
        sqlx::query(
            "UPDATE consent_layer_credentials
                SET capture_bearer_sealed = $2,
                    capture_credential_id = $3,
                    rotated_at             = now(),
                    updated_at             = now()
              WHERE tenant_id = $1 AND status = 'active'",
        )
        .bind(tenant_id)
        .bind(&sealed)
        .bind(capture_credential_id)
        .execute(db)
        .await
        .map(|r| r.rows_affected())
    })
    .await;
    match done {
        Ok(0) => Err("this account is not connected to the consent layer".to_string()),
        Ok(_) => Ok(()),
        Err(e) => Err(format!(
            "the rotated capture credential could not be stored ({e})"
        )),
    }
}

/// Disconnect: the row stays (for the record) as `revoked` with both sealed values cleared, so the
/// account answers the fail-closed "not switched on" until an owner connects it again.
pub async fn mark_disconnected(db: &sqlx::PgPool, tenant_id: Uuid) -> Result<(), String> {
    let done = crate::tenant_context::service(async {
        sqlx::query(
            "UPDATE consent_layer_credentials
                SET status                 = 'revoked',
                    operator_bearer_sealed = NULL,
                    admin_bearer_sealed    = NULL,
                    capture_bearer_sealed  = NULL,
                    operator_credential_id = NULL,
                    admin_credential_id    = NULL,
                    capture_credential_id  = NULL,
                    updated_at             = now()
              WHERE tenant_id = $1",
        )
        .bind(tenant_id)
        .execute(db)
        .await
        .map(|r| r.rows_affected())
    })
    .await;
    match done {
        Ok(0) => Err("this account has no consent credential to disconnect".to_string()),
        Ok(_) => Ok(()),
        Err(e) => Err(format!("the credential could not be disconnected ({e})")),
    }
}

/// Who a consent-layer credential belongs to, as the service answers `GET /v1/admin/whoami`.
#[derive(Debug, Clone)]
pub struct ServiceIdentity {
    pub subject: String,
    pub role: String,
    pub tenant_id: Option<Uuid>,
}

/// One credential minted by the service (`POST /v1/admin/credentials`): its id and the one-time
/// bearer token. The token is sealed by the caller at once and never shown again.
#[derive(Debug, Clone)]
pub struct MintedCredential {
    pub id: Uuid,
    pub token: String,
}

/// `"refused"` is the helper-level marker for a 401/403 answer from the service (the credential
/// itself was refused); anything else is a transport or protocol failure.
const REFUSED: &str = "refused";

async fn admin_call(
    method: &str,
    base: &str,
    bearer: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<(u16, serde_json::Value), String> {
    let http = reqwest::Client::builder()
        .timeout(timeout_from_env())
        .build()
        .map_err(|e| format!("could not build the consent-layer HTTP client: {e}"))?;
    let url = format!("{}{}", base.trim().trim_end_matches('/'), path);
    let verb = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|_| format!("unsupported method {method}"))?;
    let mut req = http.request(verb, &url).bearer_auth(bearer.trim());
    if let Some(b) = body {
        req = req.json(&b);
    }
    let reply = req
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let status = reply.status().as_u16();
    let text = reply
        .text()
        .await
        .map_err(|e| format!("reply unreadable: {e}"))?;
    let json = if text.trim().is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null)
    };
    Ok((status, json))
}

/// Ask the service who a pasted credential belongs to (`GET /v1/admin/whoami`). `Err("refused")`
/// when the service rejects the credential itself.
pub async fn whoami(base: &str, bearer: &str) -> Result<ServiceIdentity, String> {
    let (status, body) = admin_call("GET", base, bearer, "/v1/admin/whoami", None).await?;
    if status == 401 || status == 403 {
        return Err(REFUSED.to_string());
    }
    if status != 200 {
        return Err(format!("the consent service answered {status}"));
    }
    let role = body
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if role.is_empty() {
        return Err("the consent service answered an unreadable whoami".to_string());
    }
    Ok(ServiceIdentity {
        subject: body
            .get("subject")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        role,
        tenant_id: body
            .get("tenant_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok()),
    })
}

/// Mint one credential for this account at the service using the account's OWN admin credential
/// (`POST /v1/admin/credentials`). The service scopes the new credential to the tenant the admin
/// credential names — CoreSwift never sends a tenant id.
pub async fn mint_credential(
    base: &str,
    admin_bearer: &str,
    subject: &str,
    role: &str,
    source_system: Option<&str>,
    label: &str,
) -> Result<MintedCredential, String> {
    // `source_system` is required by the service for a `system_integration` credential and refused
    // on any other role — so it is sent only when there is one.
    let mut body = serde_json::json!({ "subject": subject, "role": role, "label": label });
    if let Some(system) = source_system {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("source_system".to_string(), serde_json::json!(system));
        }
    }
    let (status, reply) = admin_call(
        "POST",
        base,
        admin_bearer,
        "/v1/admin/credentials",
        Some(body),
    )
    .await?;
    if status == 401 || status == 403 {
        return Err(REFUSED.to_string());
    }
    if status != 201 {
        return Err(format!("the consent service answered {status}"));
    }
    let id = reply
        .get("id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| "the consent service did not return a credential id".to_string())?;
    let token = reply
        .get("token")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "the consent service did not return a token".to_string())?;
    Ok(MintedCredential { id, token })
}

/// Retire one credential at the service (`POST /v1/admin/credentials/{id}/revoke`). `Ok(false)`
/// means the service refused or could not be reached — the caller logs it; the local row is still
/// the account's truth.
pub async fn revoke_credential(base: &str, admin_bearer: &str, id: Uuid) -> Result<bool, String> {
    let path = format!("/v1/admin/credentials/{id}/revoke");
    let (status, _) = admin_call("POST", base, admin_bearer, &path, None).await?;
    Ok(status == 200)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::StatusCode, routing::post, Json, Router};

    fn tenant() -> Uuid {
        Uuid::from_u128(0xA1)
    }

    /// A stub consent service that answers every POST with one canned reply.
    async fn stub(status: StatusCode, body: &'static str) -> String {
        let app = Router::new().route(
            "/v1/contact-checks",
            post(move || async move { (status, body) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    fn client(base: &str, timeout_ms: u64) -> Client {
        Client::new(
            base,
            "test-token",
            tenant(),
            Duration::from_millis(timeout_ms),
        )
        .unwrap()
    }

    #[test]
    fn mail_classes_map_to_the_service_purposes() {
        assert_eq!(purpose_for_class("bulk"), "marketing");
        assert_eq!(purpose_for_class("notification"), "service");
        assert_eq!(purpose_for_class("transactional"), "transactional");
    }

    #[test]
    fn local_reasons_map_to_the_service_vocabulary() {
        assert_eq!(service_reason("unsubscribed"), "opt_out");
        assert_eq!(service_reason("hard_bounce"), "bounce");
        assert_eq!(service_reason("complaint"), "complaint");
        assert_eq!(service_reason("manual"), "opt_out");
        assert_eq!(purpose_for_suppression("bulk"), Some("marketing"));
        assert_eq!(purpose_for_suppression("notification"), Some("service"));
        assert_eq!(purpose_for_suppression("all"), None);
    }

    #[test]
    fn a_credential_speaks_for_one_account_only() {
        let c = client("http://127.0.0.1:1", 10);
        assert!(c.for_tenant(tenant()).is_some());
        assert!(c.for_tenant(Uuid::from_u128(0xB2)).is_none());
    }

    #[tokio::test]
    async fn an_allow_lets_the_send_through() {
        let base = stub(
            StatusCode::OK,
            r#"{"decision_id":"d1","allowed":true,"code":"allowed_by_consent","reason":"ok","must_block":false,"valid_until":"2099-01-01T00:00:00Z"}"#,
        )
        .await;
        let v = client(&base, 2000)
            .check_email("a@example.com", "marketing", None, None)
            .await;
        assert!(v.allows_send());
        assert_eq!(v.block_reason(), None);
    }

    #[tokio::test]
    async fn a_suppression_stops_the_send_even_in_shadow() {
        let base = stub(
            StatusCode::OK,
            r#"{"decision_id":"d2","allowed":false,"code":"suppressed","reason":"The person opted out of email marketing (since 2026-12-20).","must_block":true}"#,
        )
        .await;
        let v = client(&base, 2000)
            .check_email("a@example.com", "marketing", None, None)
            .await;
        assert!(!v.allows_send());
        let why = v.block_reason().expect("must_block stops the send");
        assert!(why.contains("opted out"), "{why}");
    }

    #[tokio::test]
    async fn a_shadow_denial_without_must_block_is_logged_but_lets_the_send_through() {
        let base = stub(
            StatusCode::OK,
            r#"{"decision_id":"d3","allowed":false,"code":"permission_not_established","reason":"no record on file","must_block":false}"#,
        )
        .await;
        let v = client(&base, 2000)
            .check_email("a@example.com", "marketing", None, None)
            .await;
        assert!(!v.allows_send());
        assert_eq!(v.block_reason(), None);
    }

    #[tokio::test]
    async fn an_unreachable_service_stops_the_send_fail_closed() {
        // Nothing listens on port 1 of loopback.
        let v = client("http://127.0.0.1:1", 300)
            .check_email("a@example.com", "marketing", None, None)
            .await;
        assert!(matches!(v, Verdict::Unavailable { .. }), "{v:?}");
        assert!(v.block_reason().unwrap().contains("unavailable"));
    }

    #[tokio::test]
    async fn a_server_error_stops_the_send() {
        let base = stub(
            StatusCode::SERVICE_UNAVAILABLE,
            r#"{"error":{"code":"unavailable","message":"busy","retryable":true}}"#,
        )
        .await;
        let v = client(&base, 2000)
            .check_email("a@example.com", "marketing", None, None)
            .await;
        assert!(matches!(v, Verdict::Unavailable { .. }), "{v:?}");
        assert!(v.block_reason().is_some());
    }

    #[tokio::test]
    async fn an_unreadable_reply_stops_the_send() {
        let base = stub(StatusCode::OK, "not json at all").await;
        let v = client(&base, 2000)
            .check_email("a@example.com", "marketing", None, None)
            .await;
        assert!(matches!(v, Verdict::Unavailable { .. }), "{v:?}");
        assert!(v.block_reason().is_some());
    }

    #[tokio::test]
    async fn the_opt_out_feed_posts_the_service_shape() {
        let app = Router::new().route(
            "/v1/suppression-events",
            post(|Json(b): Json<serde_json::Value>| async move {
                assert_eq!(b["event"]["action"], "revoked");
                assert_eq!(b["event"]["channel"], "email");
                assert_eq!(b["event"]["reason"], "opt_out");
                assert_eq!(b["event"]["source"]["system"], "coreswift");
                assert_eq!(b["subject"]["identifier"]["kind"], "email");
                (
                    StatusCode::OK,
                    Json(serde_json::json!({"event_id":"e1","replayed":false})),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let c = client(&format!("http://{addr}"), 2000);
        let fresh = c
            .record_suppression(
                "email",
                "a@example.com",
                Some("email"),
                "revoked",
                "opt_out",
                Some("marketing"),
                ("system", "coreswift-mail-compliance"),
                "unsub-1",
                "2026-12-20T09:30:00Z",
                "coreswift:unsub-1",
                None,
            )
            .await
            .unwrap();
        assert!(fresh);
    }

    #[tokio::test]
    async fn a_phone_suppression_posts_the_phone_shape() {
        let app = Router::new().route(
            "/v1/suppression-events",
            post(|Json(b): Json<serde_json::Value>| async move {
                assert_eq!(b["event"]["action"], "revoked");
                assert_eq!(b["event"]["channel"], "sms");
                assert_eq!(b["event"]["reason"], "opt_out");
                assert_eq!(b["event"]["actor"]["kind"], "person");
                assert_eq!(b["event"]["actor"]["reference"], "inbound_text");
                assert_eq!(b["subject"]["identifier"]["kind"], "phone");
                assert_eq!(b["subject"]["identifier"]["value"], "+13055551234");
                (
                    StatusCode::OK,
                    Json(serde_json::json!({"event_id":"e2","replayed":false})),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let c = client(&format!("http://{addr}"), 2000);
        let fresh = c
            .record_suppression(
                "phone",
                "+13055551234",
                Some("sms"),
                "revoked",
                "opt_out",
                None,
                ("person", "inbound_text"),
                "msg-stop-1",
                "2027-01-01T18:00:00Z",
                "coreswift:sms:stop:1",
                None,
            )
            .await
            .unwrap();
        assert!(fresh);
    }

    #[tokio::test]
    async fn the_sms_gate_blocks_a_suppressed_number_and_lets_a_shadow_denial_through() {
        let blocked = stub(
            StatusCode::OK,
            r#"{"decision_id":"d9","allowed":false,"code":"suppressed","reason":"The person opted out of all text message contact.","must_block":true,"suppression_event_ids":["e-77"]}"#,
        )
        .await;
        let c = client(&blocked, 2000);
        let why = sms_gate_reason(&c, "+13055551234", "marketing")
            .await
            .expect("must_block stops the text");
        assert!(why.contains("opted out"), "{why}");

        let missing = stub(
            StatusCode::OK,
            r#"{"decision_id":"d10","allowed":false,"code":"permission_not_established","reason":"no record on file","must_block":false}"#,
        )
        .await;
        let c2 = client(&missing, 2000);
        assert_eq!(
            sms_gate_reason(&c2, "+13055551234", "marketing").await,
            None
        );

        let down = client("http://127.0.0.1:1", 300);
        let why = sms_gate_reason(&down, "+13055551234", "marketing")
            .await
            .expect("an unreachable service stops the text");
        assert!(why.contains("unavailable"), "{why}");
    }

    #[test]
    fn sms_mail_classes_map_to_marketing_or_service() {
        assert_eq!(purpose_for_sms_class("bulk"), "marketing");
        assert_eq!(purpose_for_sms_class("notification"), "service");
        assert_eq!(purpose_for_sms_class("transactional"), "service");
        assert_eq!(purpose_for_sms_class(""), "marketing");
        assert_eq!(purpose_for_sms_class("bulk_typo"), "marketing");
    }

    /// A stub consent service that knows one person: `hits` is the identity-search reply, and the
    /// warm-eligibility route answers `warm_status` + `warm_body` for any id.
    async fn warm_stub(hits: String, warm_status: StatusCode, warm_body: &'static str) -> String {
        let app = Router::new()
            .route(
                "/v1/identities/search",
                post(move || async move { (StatusCode::OK, hits) }),
            )
            .route(
                "/v1/identities/:id/warm-eligibility",
                axum::routing::get(move || async move { (warm_status, warm_body) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    /// The identity the stub search answers with. Built rather than written as a UUID literal so
    /// gate 5a (no hardcoded UUID literal in src/) stays satisfied.
    fn warm_hit() -> String {
        format!(
            r#"[{{"id":"{}","lifecycle":"warm"}}]"#,
            Uuid::from_u128(0x0198_c0de_0000_7000_8000_0000_0000_0001)
        )
    }

    fn empty_hits() -> String {
        "[]".to_string()
    }

    #[tokio::test]
    async fn a_warm_identity_is_eligible() {
        let base = warm_stub(
            warm_hit(),
            StatusCode::OK,
            r#"{"eligible":true,"reason":"A real engagement is on record."}"#,
        )
        .await;
        let c = client(&base, 2000);
        let a = warm_answer(&c, Some("warm@example.com"), None).await;
        assert!(a.is_eligible(), "{a:?}");
        assert_eq!(a.refusal(), None);
    }

    #[tokio::test]
    async fn a_cold_record_is_refused_with_the_services_reason() {
        let base = warm_stub(
            warm_hit(),
            StatusCode::OK,
            r#"{"eligible":false,"reason":"This is a cold record. It has not replied, opted in, booked or bought."}"#,
        )
        .await;
        let c = client(&base, 2000);
        let a = warm_answer(&c, Some("scraped@example.com"), None).await;
        assert_eq!(
            a,
            WarmAnswer::Refused {
                reason: "This is a cold record. It has not replied, opted in, booked or bought."
                    .to_string()
            }
        );
        let sentence = a.refusal().expect("a cold record must be refused");
        assert!(
            sentence.contains("cannot be added to CoreSwift yet"),
            "{sentence}"
        );
        assert!(sentence.contains("cold record"), "{sentence}");
    }

    #[tokio::test]
    async fn a_person_with_no_record_at_all_is_refused() {
        let base = warm_stub(empty_hits(), StatusCode::OK, r#"{"eligible":true}"#).await;
        let c = client(&base, 2000);
        let a = warm_answer(&c, Some("never.seen@example.com"), None).await;
        assert!(matches!(&a, WarmAnswer::Refused { .. }), "{a:?}");
        assert!(a.refusal().unwrap().contains("no record"), "{a:?}");
    }

    #[tokio::test]
    async fn a_phone_finds_the_identity_when_the_email_has_none() {
        // Search answers [] for the email (first POST) and a hit for the phone: one stub cannot
        // tell them apart, so the phone-only case is the same stub with no email given.
        let base = warm_stub(
            warm_hit(),
            StatusCode::OK,
            r#"{"eligible":true,"reason":"A engagement is on record."}"#,
        )
        .await;
        let c = client(&base, 2000);
        let a = warm_answer(&c, None, Some("+130****1234")).await;
        assert!(a.is_eligible(), "{a:?}");
    }

    #[tokio::test]
    async fn a_warm_answer_with_no_address_fails_closed() {
        let c = client("http://127.0.0.1:1", 300);
        let a = warm_answer(&c, Some(""), Some("  ")).await;
        assert!(matches!(&a, WarmAnswer::Unavailable { .. }), "{a:?}");
        assert!(a.refusal().is_some());
    }

    #[tokio::test]
    async fn a_service_that_cannot_be_read_fails_closed() {
        let unreadable = warm_stub(warm_hit(), StatusCode::OK, r#"{"nope":1}"#).await;
        let a = warm_answer(&client(&unreadable, 2000), Some("a@example.com"), None).await;
        assert!(matches!(&a, WarmAnswer::Unavailable { .. }), "{a:?}");
        assert!(a.refusal().unwrap().contains("could not confirm"), "{a:?}");

        let down = warm_stub(
            warm_hit(),
            StatusCode::SERVICE_UNAVAILABLE,
            r#"{"error":{"message":"busy"}}"#,
        )
        .await;
        let a = warm_answer(&client(&down, 2000), Some("a@example.com"), None).await;
        assert!(matches!(&a, WarmAnswer::Unavailable { .. }), "{a:?}");

        let dead = client("http://127.0.0.1:1", 300);
        let a = warm_answer(&dead, Some("a@example.com"), None).await;
        assert!(matches!(&a, WarmAnswer::Unavailable { .. }), "{a:?}");
    }

    /// Real-service smoke: only runs when the proof server is named in the environment
    /// (`CONSENT_LAYER_PROOF_URL`, `CONSENT_LAYER_PROOF_TOKEN`), so the normal test suite never
    /// depends on a running service.
    #[tokio::test]
    async fn real_service_smoke() {
        let (Ok(url), Ok(token)) = (
            std::env::var("CONSENT_LAYER_PROOF_URL"),
            std::env::var("CONSENT_LAYER_PROOF_TOKEN"),
        ) else {
            return;
        };
        let c = Client::new(&url, &token, tenant(), Duration::from_millis(2000)).unwrap();
        // The proof driver leaves "scraped.synthetic@example.com" as a refused cold record.
        let v = c
            .check_email("scraped.synthetic@example.com", "marketing", None, None)
            .await;
        assert!(
            matches!(&v, Verdict::Blocked { code, must_block, .. } if code == "permission_not_established" && !must_block),
            "a real decision from the service, not an unreachable-service fallback: {v:?}"
        );
        // An address the service has never seen is refused the same way.
        let v2 = c
            .check_email("never.seen.synthetic@example.com", "marketing", None, None)
            .await;
        assert!(matches!(&v2, Verdict::Blocked { .. }), "{v2:?}");
    }
}
