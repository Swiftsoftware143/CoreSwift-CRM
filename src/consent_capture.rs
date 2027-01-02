//! Consent capture on CoreSwift's public forms (kanban t_7832c786, consent-layer arm S2).
//!
//! Two public surfaces ask a person for permission in words:
//!
//!   * the public newsletter subscribe page (`/s/subscribe/:token`) — the sentence beside the
//!     Subscribe button is the `newsletter` wording, and pressing Subscribe is the affirmative act;
//!   * the public lead form (`/p/<slug>` → `POST /api/public/growth/prequal/<slug>`) — two
//!     unticked boxes, the `newsletter` sentence and the `marketing` sentence.
//!
//! The EXACT sentence shown and its version live in `consent_wording`, one row per (workspace,
//! purpose), edited in ONE place (Consents → Consent wording on your public forms). Both forms read
//! that row, so the sentence recorded on a consent event is always the sentence the person saw. A
//! changed word bumps the version; the old version is never rewritten.
//!
//! Every answer that is an answer leaves evidence: one `consent_captures` row per (submission,
//! purpose) carrying the wording + version, the form id, the submission id (the evidence
//! reference), the outcome (`granted` when the box was ticked, `denied` when a yes/no answered no)
//! and the state of its delivery to the shared consent service. The row is written BEFORE the
//! service is called, so:
//!
//!   * a ticked box → ONE `granted` event (basis `form_submission`), then ONE `form_submission`
//!     engagement naming that grant (which is what makes the person warm);
//!   * a box left empty (key absent) → NO row and NO event;
//!   * a yes/no answered no → ONE `denied` event, no engagement;
//!   * the consent service refused or unreachable → the local subscription/lead still succeeds
//!     (local flow unchanged) and the row stays `queued` with the reason. A background retry sends
//!     it later; nothing is ever invented locally.
//!
//! The local writes of each form stay in their own module; this module only records and delivers.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::consent_layer::{self, CredentialSlot};
use crate::errors::AppError;

/// The two boxes a public form can ask about, in the order the screen lists them.
pub const PURPOSES: [&str; 2] = ["newsletter", "marketing"];

/// The version an account starts on before it edits its wording.
pub const DEFAULT_VERSION: &str = "1";

/// The longest consent sentence we store (a sentence, not a policy document — the policy lives in
/// the legal library).
pub const MAX_WORDING_CHARS: usize = 600;

/// How many times the retry worker will try one queued capture before it stops trying.
pub const MAX_SYNC_ATTEMPTS: i32 = 30;

pub fn is_purpose(purpose: &str) -> bool {
    PURPOSES.contains(&purpose)
}

pub fn purpose_label(purpose: &str) -> &'static str {
    match purpose {
        "newsletter" => "Newsletter",
        "marketing" => "Marketing",
        _ => "Other",
    }
}

/// The sentence an account shows before it has edited anything. Editable in one place; a default is
/// a starting point, never a per-business constant.
pub fn default_wording(purpose: &str) -> &'static str {
    match purpose {
        "newsletter" => {
            "Yes — email me this newsletter. I can unsubscribe at any time with the link in every email."
        }
        "marketing" => {
            "Yes — email me offers, news and marketing messages. I can unsubscribe at any time with the link in every email."
        }
        _ => "",
    }
}

/// One consent sentence as this account currently shows it.
#[derive(Debug, Clone)]
pub struct Wording {
    pub purpose: String,
    pub text: String,
    pub version: String,
    /// True while the account still shows the starting sentence (no row of its own yet).
    pub is_default: bool,
    pub updated_at: Option<DateTime<Utc>>,
}

impl Wording {
    pub fn to_json(&self) -> serde_json::Value {
        json!({
            "purpose": self.purpose,
            "label": purpose_label(&self.purpose),
            "text": self.text,
            "version": self.version,
            "is_default": self.is_default,
            "updated_at": self.updated_at,
        })
    }
}

/// Clean one sentence: strip NUL, collapse runs of whitespace to ONE space, trim. What is stored is
/// exactly what the public form renders and what the consent event records, so the two can never
/// differ by a stray newline.
pub fn clean_sentence(raw: &str) -> Result<String, String> {
    let stripped = crate::security::free_text::strip_nul(raw);
    let cleaned = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return Err("Write the sentence a person agrees to before saving it.".to_string());
    }
    if cleaned.chars().count() > MAX_WORDING_CHARS {
        return Err(format!(
            "The consent sentence is too long — keep it to {MAX_WORDING_CHARS} characters or fewer so it fits beside the box."
        ));
    }
    Ok(cleaned)
}

/// The wording a form must show for one purpose: the account's own row, else the starting sentence.
pub async fn wording_for(db: &PgPool, tenant_id: Uuid, purpose: &str) -> Result<Wording, AppError> {
    let row: Option<(String, String, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT wording_text, wording_version, updated_at FROM consent_wording
         WHERE tenant_id = $1 AND purpose = $2",
    )
    .bind(tenant_id)
    .bind(purpose)
    .fetch_optional(db)
    .await?;
    match row {
        Some((text, version, updated_at)) => Ok(Wording {
            purpose: purpose.to_string(),
            text,
            version,
            is_default: false,
            updated_at,
        }),
        None => Ok(Wording {
            purpose: purpose.to_string(),
            text: default_wording(purpose).to_string(),
            version: DEFAULT_VERSION.to_string(),
            is_default: true,
            updated_at: None,
        }),
    }
}

/// Both purposes, in screen order.
pub async fn wording_all(db: &PgPool, tenant_id: Uuid) -> Result<Vec<Wording>, AppError> {
    let mut out = Vec::with_capacity(PURPOSES.len());
    for purpose in PURPOSES {
        out.push(wording_for(db, tenant_id, purpose).await?);
    }
    Ok(out)
}

/// Save one sentence. A changed word is a NEW version (`<date>.<revision>`); saving the same
/// sentence again changes nothing and keeps the version. `Ok((wording, changed))`.
pub async fn set_wording(
    db: &PgPool,
    tenant_id: Uuid,
    purpose: &str,
    raw_text: &str,
    updated_by: Option<Uuid>,
) -> Result<(Wording, bool), String> {
    if !is_purpose(purpose) {
        return Err(
            "That is not a consent purpose on the public forms. Use newsletter or marketing."
                .to_string(),
        );
    }
    let text = clean_sentence(raw_text)?;
    let current: Option<(String, String, i32)> = sqlx::query_as(
        "SELECT wording_text, wording_version, revision FROM consent_wording
         WHERE tenant_id = $1 AND purpose = $2",
    )
    .bind(tenant_id)
    .bind(purpose)
    .fetch_optional(db)
    .await
    .map_err(|e| format!("The consent wording could not be read: {e}"))?;

    // The sentence a person is shown today: the stored row, else the starting sentence.
    let shown_today = current
        .as_ref()
        .map(|(t, _, _)| t.clone())
        .unwrap_or_else(|| default_wording(purpose).to_string());
    if shown_today == text {
        let w = wording_for(db, tenant_id, purpose)
            .await
            .map_err(|e| format!("The consent wording could not be read: {e}"))?;
        return Ok((w, false));
    }

    let revision = current.as_ref().map(|(_, _, r)| r + 1).unwrap_or(1);
    let version = format!("{}.{}", Utc::now().date_naive(), revision);
    let row: (String, String, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO consent_wording
            (id, tenant_id, purpose, wording_text, wording_version, revision, updated_by)
         VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6)
         ON CONFLICT (tenant_id, purpose) DO UPDATE SET
            wording_text = EXCLUDED.wording_text,
            wording_version = EXCLUDED.wording_version,
            revision = EXCLUDED.revision,
            updated_by = EXCLUDED.updated_by,
            updated_at = now()
         RETURNING wording_text, wording_version, updated_at",
    )
    .bind(tenant_id)
    .bind(purpose)
    .bind(&text)
    .bind(&version)
    .bind(revision)
    .bind(updated_by)
    .fetch_one(db)
    .await
    .map_err(|e| format!("The consent wording could not be saved: {e}"))?;
    Ok((
        Wording {
            purpose: purpose.to_string(),
            text: row.0,
            version: row.1,
            is_default: false,
            updated_at: Some(row.2),
        },
        true,
    ))
}

/// What a form reported about its boxes. An absent key means the box was left EMPTY (no event);
/// `true` is a ticked box (`granted`); `false` is a yes/no answered NO (`denied`).
#[derive(Debug, Default, Clone, Deserialize)]
pub struct ConsentBoxes {
    #[serde(default)]
    pub newsletter: Option<bool>,
    #[serde(default)]
    pub marketing: Option<bool>,
}

impl ConsentBoxes {
    pub fn answers(&self) -> Vec<(&'static str, bool)> {
        let mut out = Vec::new();
        if let Some(granted) = self.newsletter {
            out.push(("newsletter", granted));
        }
        if let Some(granted) = self.marketing {
            out.push(("marketing", granted));
        }
        out
    }
}

/// Facts about one form submission that do not change per box.
pub struct Submission<'a> {
    pub tenant_id: Uuid,
    /// The submission id — the evidence reference recorded on every event this submission sends.
    pub submission_id: Uuid,
    /// The surface: `newsletter_public` or `prequal`.
    pub form_key: &'a str,
    /// The form's own id, e.g. `newsletter_public:<list id>` or `prequal:<slug>`.
    pub form_id: &'a str,
    pub address: &'a str,
    pub contact_id: Option<Uuid>,
}

/// The actor/evidence references for one submission.
pub fn evidence_reference(submission_id: Uuid) -> String {
    format!("coreswift:submission:{submission_id}")
}

pub fn actor_reference(submission_id: Uuid) -> String {
    format!("coreswift:person:{submission_id}")
}

/// The idempotency key of one box's event. Stable across retries, so a replay is the same event.
pub fn idempotency_key(submission_id: Uuid, purpose: &str) -> String {
    format!("{submission_id}:email:{purpose}")
}

/// Write one evidence row per answered box, `queued` for delivery. Returns the ids of the rows that
/// still need delivering (newly inserted, or an earlier attempt left them queued).
///
/// The wording is read here, at the moment the answer is recorded, so the row holds the sentence
/// the person was shown at that moment — an edit later never rewrites history.
pub async fn record_answers(
    db: &PgPool,
    sub: &Submission<'_>,
    answers: &[(&str, bool)],
) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for (purpose, granted) in answers {
        if !is_purpose(purpose) {
            continue;
        }
        let wording = match wording_for(db, sub.tenant_id, purpose).await {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!(error = %e, purpose = %purpose, "consent capture: the wording could not be read; the answer is not recorded");
                continue;
            }
        };
        let outcome = if *granted { "granted" } else { "denied" };
        let evidence = evidence_reference(sub.submission_id);
        let actor = actor_reference(sub.submission_id);
        let inserted: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO consent_captures
                (id, tenant_id, submission_id, form_key, form_id, purpose, channel, address,
                 outcome, wording_version, wording_text, actor_kind, actor_reference,
                 evidence_reference, contact_id)
             VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, 'email', $6, $7, $8, $9, 'person', $10, $11, $12)
             ON CONFLICT (tenant_id, submission_id, purpose) DO NOTHING
             RETURNING id",
        )
        .bind(sub.tenant_id)
        .bind(sub.submission_id)
        .bind(sub.form_key)
        .bind(sub.form_id)
        .bind(*purpose)
        .bind(sub.address)
        .bind(outcome)
        .bind(&wording.version)
        .bind(&wording.text)
        .bind(&actor)
        .bind(&evidence)
        .bind(sub.contact_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
        match inserted {
            Some(id) => ids.push(id),
            None => {
                // Already recorded (the same submission answered twice): deliver it only if it has
                // not been delivered yet.
                let still: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM consent_captures
                     WHERE tenant_id = $1 AND submission_id = $2 AND purpose = $3
                       AND sync_state = 'queued'",
                )
                .bind(sub.tenant_id)
                .bind(sub.submission_id)
                .bind(*purpose)
                .fetch_optional(db)
                .await
                .ok()
                .flatten();
                if let Some(id) = still {
                    ids.push(id);
                }
            }
        }
    }
    ids
}

/// One capture row as the delivery step needs it.
#[derive(Debug, sqlx::FromRow)]
pub struct CaptureRow {
    id: Uuid,
    tenant_id: Uuid,
    submission_id: Uuid,
    form_key: String,
    form_id: String,
    purpose: String,
    address: String,
    outcome: String,
    wording_version: String,
    wording_text: String,
    captured_at: DateTime<Utc>,
    actor_reference: String,
    evidence_reference: String,
    consent_event_id: Option<Uuid>,
    sync_state: String,
    sync_attempts: i32,
    last_error: Option<String>,
}

/// The `POST /v1/consent-events` body for one capture. Pure, so the shape is unit-tested without a
/// service.
pub fn build_event_json(row: &CaptureRow) -> serde_json::Value {
    let granted = row.outcome == "granted";
    let mut event = json!({
        "action": if granted { "granted" } else { "denied" },
        "channel": "email",
        "purpose": row.purpose,
        "source": {
            "system": "coreswift",
            "record_id": row.submission_id.to_string(),
            // The service's source context takes ids only (form_id, campaign_id, agent_id,
            // publication, city) — an unknown key is refused 400. The form key travels with the
            // evidence payload instead.
            "context": { "form_id": row.form_id },
        },
        "wording": { "version": row.wording_version, "text": row.wording_text },
        "captured_at": row.captured_at,
        "actor": { "kind": "person", "reference": row.actor_reference },
        "evidence": {
            "reference": row.evidence_reference,
            "payload": if granted {
                json!({ "checkbox": "checked_by_person", "form_key": row.form_key })
            } else {
                json!({ "answer": "no", "form_key": row.form_key })
            },
        },
        "idempotency_key": idempotency_key(row.submission_id, &row.purpose),
    });
    if granted {
        if let Some(obj) = event.as_object_mut() {
            obj.insert("basis".to_string(), json!("form_submission"));
        }
    }
    json!({
        "subject": { "identifier": { "kind": "email", "value": row.address } },
        "event": event,
    })
}

/// The `POST /v1/identities/resolve` body for one capture's address.
pub fn build_resolve_json(row: &CaptureRow) -> serde_json::Value {
    json!({
        "identifiers": [{ "kind": "email", "value": row.address }],
        "source_record_id": row.submission_id.to_string(),
        "create_if_missing": true,
    })
}

/// The `POST /v1/engagement-events` body naming a grant — the form submission that makes the person
/// warm. Only a granted box sends this.
pub fn build_engagement_json(row: &CaptureRow, grant_id: Uuid) -> serde_json::Value {
    json!({
        "subject": { "identifier": { "kind": "email", "value": row.address } },
        "engagement": {
            "kind": "form_submission",
            "source_system": "coreswift",
            "source_record_id": row.submission_id.to_string(),
            "permission_event_id": grant_id,
            "occurred_at": row.captured_at,
            "actor": { "kind": "person", "reference": row.actor_reference },
            "idempotency_key": format!("{}:engagement:{}", row.submission_id, row.purpose),
        }
    })
}

fn first_words(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(180).collect()
}

fn service_message(body: &serde_json::Value) -> String {
    body.get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .map(first_words)
        .unwrap_or_else(|| first_words(&body.to_string()))
}

/// Deliver one queued capture to the shared consent service, as this account.
///
/// Nothing is invented: the row moves to `sent` only after the service returned an event id for it
/// (and, for a grant, accepted the engagement naming that event). A refusal is recorded with its
/// sentence (`refused`); a service that cannot be reached stays `queued` for the retry worker.
pub async fn sync_capture(db: &PgPool, capture_id: Uuid) -> Result<(), String> {
    let row: Option<CaptureRow> = sqlx::query_as(
        "SELECT id, tenant_id, submission_id, form_key, form_id, purpose, address, outcome,
                wording_version, wording_text, captured_at, actor_reference, evidence_reference,
                consent_event_id, sync_state, sync_attempts, last_error
         FROM consent_captures WHERE id = $1",
    )
    .bind(capture_id)
    .fetch_optional(db)
    .await
    .map_err(|e| format!("the capture row could not be read: {e}"))?;
    let Some(row) = row else {
        return Ok(());
    };
    if row.sync_state != "queued" {
        return Ok(());
    }

    let Some(client) =
        consent_layer::client_for_account(db, row.tenant_id, CredentialSlot::Capture).await
    else {
        // Say WHICH of the two states the account is in: never connected, or connected by an older
        // CoreSwift that did not mint the capture credential yet (one Rotate issues it).
        let connected =
            consent_layer::client_for_account(db, row.tenant_id, CredentialSlot::Operator)
                .await
                .is_some();
        let why = if connected {
            "this account's public-form capture credential has not been issued yet — press Rotate working credential on the Consents screen and the waiting answers are sent"
        } else {
            "this account is not connected to the consent layer yet, so the grant is queued"
        };
        mark_queued(db, row.id, row.sync_attempts, why).await;
        tracing::info!(capture = %row.id, tenant = %row.tenant_id, "consent capture queued: {why}");
        return Err(why.to_string());
    };

    let resolve = build_resolve_json(&row);
    let (status, body) = match client
        .call_api("POST", "/v1/identities/resolve", Some(&resolve))
        .await
    {
        Ok(v) => v,
        Err(e) => {
            let why = format!(
                "the consent service could not be reached: {}",
                first_words(&e)
            );
            mark_queued(db, row.id, row.sync_attempts, &why).await;
            tracing::warn!(capture = %row.id, "{why}");
            return Err(why);
        }
    };
    if status != 200 || body.get("identity_id").and_then(|v| v.as_str()).is_none() {
        let why = format!(
            "the consent service did not resolve the address (HTTP {status}): {}",
            service_message(&body)
        );
        if status >= 500 || status == 429 {
            mark_queued(db, row.id, row.sync_attempts, &why).await;
        } else {
            mark_refused(db, row.id, &why).await;
        }
        tracing::warn!(capture = %row.id, "{why}");
        return Err(why);
    }

    let event = build_event_json(&row);
    let (status, body) = match client
        .call_api("POST", "/v1/consent-events", Some(&event))
        .await
    {
        Ok(v) => v,
        Err(e) => {
            let why = format!(
                "the consent service could not be reached: {}",
                first_words(&e)
            );
            mark_queued(db, row.id, row.sync_attempts, &why).await;
            tracing::warn!(capture = %row.id, "{why}");
            return Err(why);
        }
    };
    let event_id = body
        .get("event_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok());
    let Some(event_id) = event_id else {
        let why = format!(
            "the consent service refused the event (HTTP {status}): {}",
            service_message(&body)
        );
        if status >= 500 || status == 429 {
            mark_queued(db, row.id, row.sync_attempts, &why).await;
        } else {
            mark_refused(db, row.id, &why).await;
        }
        tracing::warn!(capture = %row.id, "{why}");
        return Err(why);
    };

    // A granted box also sends the form_submission engagement naming the grant — that is what
    // makes the person warm. A denial has no grant to name and sends no engagement.
    let mut engagement_id: Option<Uuid> = None;
    if row.outcome == "granted" {
        let engagement = build_engagement_json(&row, event_id);
        match client
            .call_api("POST", "/v1/engagement-events", Some(&engagement))
            .await
        {
            Ok((st, b)) if (200..300).contains(&st) => {
                engagement_id = b
                    .get("engagement_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok());
                if engagement_id.is_none() {
                    let why = format!(
                        "the form submission engagement was not accepted (HTTP {st}): {}",
                        service_message(&b)
                    );
                    // The grant is on record; keep the row queued so a retry replays the same
                    // event (idempotent) and sends the engagement again.
                    mark_queued_with_event(db, row.id, &why, event_id).await;
                    tracing::warn!(capture = %row.id, "{why}");
                    return Err(why);
                }
            }
            Ok((st, b)) => {
                let why = format!(
                    "the form submission engagement was refused (HTTP {st}): {}",
                    service_message(&b)
                );
                if st >= 500 || st == 429 {
                    mark_queued_with_event(db, row.id, &why, event_id).await;
                } else {
                    mark_refused_with_event(db, row.id, &why, event_id).await;
                }
                tracing::warn!(capture = %row.id, "{why}");
                return Err(why);
            }
            Err(e) => {
                let why = format!(
                    "the consent service could not be reached for the engagement: {}",
                    first_words(&e)
                );
                mark_queued_with_event(db, row.id, &why, event_id).await;
                tracing::warn!(capture = %row.id, "{why}");
                return Err(why);
            }
        }
    }

    sqlx::query(
        "UPDATE consent_captures SET
            consent_event_id = $2, engagement_id = $3, sync_state = 'sent',
            sync_attempts = sync_attempts + 1, last_error = NULL, synced_at = now(), updated_at = now()
         WHERE id = $1",
    )
    .bind(row.id)
    .bind(event_id)
    .bind(engagement_id)
    .execute(db)
    .await
    .map_err(|e| format!("the capture row could not be marked sent: {e}"))?;
    tracing::info!(
        capture = %row.id,
        tenant = %row.tenant_id,
        purpose = %row.purpose,
        outcome = %row.outcome,
        "consent capture delivered to the consent service (event {event_id})"
    );
    Ok(())
}

async fn mark_queued(db: &PgPool, id: Uuid, attempts: i32, why: &str) {
    if attempts + 1 >= MAX_SYNC_ATTEMPTS {
        // Still not delivered after every retry: keep it queued (never invent a delivery) and say
        // so plainly on the row and in the log.
        let _ = sqlx::query(
            "UPDATE consent_captures SET sync_attempts = sync_attempts + 1, last_error = $2, updated_at = now()
             WHERE id = $1",
        )
        .bind(id)
        .bind(format!("{why} (still queued after {} attempts)", attempts + 1))
        .execute(db)
        .await;
        return;
    }
    let _ = sqlx::query(
        "UPDATE consent_captures SET sync_attempts = sync_attempts + 1, last_error = $2, updated_at = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(why)
    .execute(db)
    .await;
}

async fn mark_refused(db: &PgPool, id: Uuid, why: &str) {
    let _ = sqlx::query(
        "UPDATE consent_captures SET sync_state = 'refused', sync_attempts = sync_attempts + 1,
            last_error = $2, updated_at = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(why)
    .execute(db)
    .await;
}

async fn mark_queued_with_event(db: &PgPool, id: Uuid, why: &str, event_id: Uuid) {
    let _ = sqlx::query(
        "UPDATE consent_captures SET consent_event_id = $3, sync_attempts = sync_attempts + 1,
            last_error = $2, updated_at = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(format!(
        "{why} (grant event {event_id} accepted; the engagement is retried)"
    ))
    .bind(event_id)
    .execute(db)
    .await;
}

async fn mark_refused_with_event(db: &PgPool, id: Uuid, why: &str, event_id: Uuid) {
    let _ = sqlx::query(
        "UPDATE consent_captures SET consent_event_id = $3, sync_state = 'refused',
            sync_attempts = sync_attempts + 1, last_error = $2, updated_at = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(why)
    .bind(event_id)
    .execute(db)
    .await;
}

/// The retry worker's tick: deliver captures still waiting, oldest first. Runs in the SERVICE
/// scope (a background job); every row carries its own tenant and speaks with that account's own
/// credential. Returns how many it tried.
pub async fn retry_queued(db: &PgPool, limit: i64) -> usize {
    let rows: Result<Vec<Uuid>, sqlx::Error> = sqlx::query_scalar(
        "SELECT id FROM consent_captures
         WHERE sync_state = 'queued' AND sync_attempts < $2
           AND updated_at < now() - interval '75 seconds'
         ORDER BY updated_at ASC LIMIT $1",
    )
    .bind(limit)
    .bind(MAX_SYNC_ATTEMPTS)
    .fetch_all(db)
    .await;
    let ids = match rows {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!(error = %e, "consent capture: the retry queue could not be read");
            return 0;
        }
    };
    let mut tried = 0usize;
    for id in ids {
        let _ = sync_capture(db, id).await;
        tried += 1;
    }
    tried
}

/// Deliver the given captures now (the background step a public form starts after it answered).
pub async fn deliver(db: &PgPool, ids: Vec<Uuid>) {
    for id in ids {
        let _ = sync_capture(db, id).await;
    }
}

/// The most recent captures for one account, newest first — what the Consents screen shows under
/// the wording editor.
pub async fn recent_for_tenant(
    db: &PgPool,
    tenant_id: Uuid,
    limit: i64,
) -> Result<Vec<serde_json::Value>, AppError> {
    let rows: Vec<CaptureRow> = sqlx::query_as(
        "SELECT id, tenant_id, submission_id, form_key, form_id, purpose, address, outcome,
                wording_version, wording_text, captured_at, actor_reference, evidence_reference,
                consent_event_id, sync_state, sync_attempts, last_error
         FROM consent_captures WHERE tenant_id = $1
         ORDER BY captured_at DESC, id DESC LIMIT $2",
    )
    .bind(tenant_id)
    .bind(limit.clamp(1, 100))
    .fetch_all(db)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "submission_id": r.submission_id,
                "form_key": r.form_key,
                "form_id": r.form_id,
                "purpose": r.purpose,
                "purpose_label": purpose_label(&r.purpose),
                "address_masked": mask_address(&r.address),
                "outcome": r.outcome,
                "wording_version": r.wording_version,
                "wording_text": r.wording_text,
                "captured_at": r.captured_at,
                "evidence_reference": r.evidence_reference,
                "consent_event_id": r.consent_event_id,
                "sync_state": r.sync_state,
                "sync_attempts": r.sync_attempts,
                "last_error": r.last_error,
                "form_id_label": form_label(&r.form_key),
            })
        })
        .collect())
}

pub fn form_label(form_key: &str) -> &'static str {
    match form_key {
        "newsletter_public" => "Newsletter subscribe page",
        "prequal" => "Lead form",
        _ => "Public form",
    }
}

/// `riley@example.com` → `r***@example.com`, the way the Consents screen shows an address.
pub fn mask_address(address: &str) -> String {
    let a = address.trim();
    match a.split_once('@') {
        Some((local, domain)) if !local.is_empty() => {
            let first = local.chars().next().unwrap_or('*');
            format!("{first}***@{domain}")
        }
        _ => a.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(outcome: &str) -> CaptureRow {
        CaptureRow {
            id: Uuid::from_u128(1),
            tenant_id: Uuid::from_u128(2),
            submission_id: Uuid::from_u128(3),
            form_key: "prequal".into(),
            form_id: "prequal:spring-offer".into(),
            purpose: "marketing".into(),
            address: "riley@example.com".into(),
            outcome: outcome.into(),
            wording_version: "2027-01-02.2".into(),
            wording_text: "Yes — email me offers.".into(),
            captured_at: DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap(),
            actor_reference: actor_reference(Uuid::from_u128(3)),
            evidence_reference: evidence_reference(Uuid::from_u128(3)),
            consent_event_id: None,
            sync_state: "queued".into(),
            sync_attempts: 0,
            last_error: None,
        }
    }

    #[test]
    fn clean_sentence_collapses_whitespace_and_refuses_blank() {
        assert_eq!(
            clean_sentence("  Yes  —  email me.\n\tThanks.  ").unwrap(),
            "Yes — email me. Thanks."
        );
        assert!(clean_sentence("   \n ").is_err());
        assert!(clean_sentence(&"a".repeat(MAX_WORDING_CHARS + 1)).is_err());
        assert!(clean_sentence(&"a".repeat(MAX_WORDING_CHARS)).is_ok());
    }

    #[test]
    fn default_wording_exists_for_every_purpose() {
        for p in PURPOSES {
            assert!(default_wording(p).len() > 20, "{p} has a real sentence");
            assert!(
                clean_sentence(default_wording(p)).is_ok(),
                "{p} fits the cap"
            );
            assert_ne!(purpose_label(p), "Other");
        }
        assert!(default_wording("other").is_empty());
    }

    #[test]
    fn a_box_left_empty_is_not_an_answer_and_a_no_is_denied() {
        let empty = ConsentBoxes::default();
        assert!(empty.answers().is_empty(), "no key → no event");
        let no = ConsentBoxes {
            newsletter: Some(false),
            marketing: None,
        };
        assert_eq!(
            no.answers(),
            vec![("newsletter", false)],
            "a no is an answer"
        );
        let yes = ConsentBoxes {
            newsletter: None,
            marketing: Some(true),
        };
        assert_eq!(yes.answers(), vec![("marketing", true)]);
        let both = ConsentBoxes {
            newsletter: Some(true),
            marketing: Some(true),
        };
        assert_eq!(both.answers().len(), 2);
    }

    #[test]
    fn the_grant_carries_the_exact_wording_version_form_id_and_evidence() {
        let r = row("granted");
        let body = build_event_json(&r);
        let ev = &body["event"];
        assert_eq!(ev["action"], "granted");
        assert_eq!(ev["basis"], "form_submission");
        assert_eq!(ev["channel"], "email");
        assert_eq!(ev["purpose"], "marketing");
        assert_eq!(ev["wording"]["text"], "Yes — email me offers.");
        assert_eq!(ev["wording"]["version"], "2027-01-02.2");
        assert_eq!(ev["source"]["system"], "coreswift");
        assert_eq!(ev["source"]["context"]["form_id"], "prequal:spring-offer");
        assert_eq!(
            ev["evidence"]["reference"],
            format!("coreswift:submission:{}", Uuid::from_u128(3))
        );
        assert_eq!(ev["evidence"]["payload"]["checkbox"], "checked_by_person");
        assert_eq!(ev["evidence"]["payload"]["form_key"], "prequal");
        // The service's source context takes ids only: an extra key here is a 400.
        let ctx = ev["source"]["context"].as_object().expect("context object");
        assert!(
            ctx.keys().all(
                |k| ["form_id", "campaign_id", "agent_id", "publication", "city"]
                    .contains(&k.as_str())
            ),
            "unknown key in source context: {ctx:?}"
        );
        assert_eq!(
            ev["idempotency_key"],
            format!("{}:email:marketing", Uuid::from_u128(3))
        );
        assert_eq!(body["subject"]["identifier"]["kind"], "email");
        assert_eq!(body["subject"]["identifier"]["value"], "riley@example.com");
    }

    #[test]
    fn a_denial_has_no_basis_and_no_grant() {
        let r = row("denied");
        let body = build_event_json(&r);
        let ev = &body["event"];
        assert_eq!(ev["action"], "denied");
        assert!(ev.get("basis").is_none(), "only a grant has a basis");
        assert_eq!(ev["evidence"]["payload"]["answer"], "no");
        // The wording the person said no to is still recorded.
        assert_eq!(ev["wording"]["text"], "Yes — email me offers.");
    }

    #[test]
    fn the_engagement_names_the_grant() {
        let r = row("granted");
        let grant = Uuid::from_u128(99);
        let body = build_engagement_json(&r, grant);
        let eng = &body["engagement"];
        assert_eq!(eng["kind"], "form_submission");
        assert_eq!(eng["source_system"], "coreswift");
        assert_eq!(eng["permission_event_id"], grant.to_string());
        assert_eq!(
            eng["idempotency_key"],
            format!("{}:engagement:marketing", Uuid::from_u128(3))
        );
        assert_eq!(eng["actor"]["kind"], "person");
    }

    #[test]
    fn an_address_is_masked_on_read() {
        assert_eq!(mask_address("riley@example.com"), "r***@example.com");
        assert_eq!(mask_address("x@example.invalid"), "x***@example.invalid");
        assert_eq!(mask_address(""), "");
    }
}
