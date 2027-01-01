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
    #[allow(clippy::too_many_arguments)]
    pub async fn record_suppression(
        &self,
        identifier_kind: &str,
        identifier: &str,
        channel: Option<&str>,
        reason: &str,
        purpose: Option<&str>,
        actor: (&str, &str),
        source_record_id: &str,
        captured_at: &str,
        idempotency_key: &str,
    ) -> Result<bool, String> {
        let mut event = serde_json::json!({
            "action": "revoked",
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
                "consent layer refused the opt-out (HTTP {}): {}",
                status.as_u16(),
                first_words(&text)
            ));
        }
        let replayed = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("replayed").and_then(|b| b.as_bool()))
            .unwrap_or(false);
        Ok(!replayed)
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

/// Mirror a local opt-out / bounce / complaint to the consent service — best effort, in the
/// background. The local row is already written and the local gate already honours it; a failed
/// mirror is logged for the daily reconciliation, never thrown back at the person opting out.
pub fn mirror_suppression(
    tenant_id: Uuid,
    address: &str,
    local_reason: &str,
    mail_class: &str,
    source: &str,
) {
    let Some(client) = cached_client()
        .and_then(|c| c.for_tenant(tenant_id))
        .cloned()
    else {
        return;
    };
    let address = address.trim().to_lowercase();
    let reason = service_reason(local_reason);
    let purpose = purpose_for_suppression(mail_class);
    let source = source.to_string();
    let idempotency_key = format!("coreswift:suppression:{tenant_id}:{address}:{mail_class}");
    tokio::spawn(async move {
        let captured_at = chrono::Utc::now().to_rfc3339();
        if let Err(e) = client
            .record_suppression(
                "email",
                &address,
                Some("email"),
                reason,
                purpose,
                ("system", "coreswift-mail-compliance"),
                &source,
                &captured_at,
                &idempotency_key,
            )
            .await
        {
            tracing::warn!(tenant = %tenant_id, "consent layer opt-out mirror failed: {e}");
        }
    });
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
    let row: Option<(Option<String>, Option<String>)> = crate::tenant_context::service(async {
        sqlx::query_as(
            "SELECT operator_bearer_sealed, admin_bearer_sealed FROM consent_layer_credentials \
              WHERE tenant_id = $1",
        )
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
    })
    .await;
    if let Some((op, admin)) = row {
        let sealed = match slot {
            CredentialSlot::Operator => op,
            CredentialSlot::Admin => admin,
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
                "opt_out",
                Some("marketing"),
                ("system", "coreswift-mail-compliance"),
                "unsub-1",
                "2026-12-20T09:30:00Z",
                "coreswift:unsub-1",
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
                "opt_out",
                None,
                ("person", "inbound_text"),
                "msg-stop-1",
                "2027-01-01T18:00:00Z",
                "coreswift:sms:stop:1",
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
