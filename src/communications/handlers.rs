use super::providers;
use crate::auth::models::Claims;
use crate::errors::{validate_pagination, ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// The statuses an outbound message can hold. Used to refuse a nonsense `?status=` filter instead of
/// silently answering an empty page — an empty page reads as "nothing failed", which is the one wrong
/// answer on a delivery panel.
const KNOWN_MESSAGE_STATUSES: [&str; 7] = [
    "pending",
    "queued",
    "sending",
    "sent",
    "failed",
    "suppressed",
    "cancelled",
];

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
pub struct OutboundMessage {
    pub id: Uuid,
    /// NULLABLE, and one row holds NULL today: a system-wide message has no tenant. Decoded as Option so
    /// one such row cannot fail an entire page with a 500 (the gate caught this: 1/246 rows).
    pub tenant_id: Option<Uuid>,
    pub channel: String,
    pub to_address: String,
    pub subject: Option<String>,
    pub body: String,
    pub status: String,
    pub sent_at: Option<chrono::DateTime<chrono::Utc>>,
    pub error_message: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
pub struct MessageTemplate {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub channel: String,
    pub subject: Option<String>,
    pub body: String,
    pub variables: serde_json::Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, serde::Deserialize)]
pub struct SendRequest {
    pub channel: String,
    pub to: String,
    pub subject: Option<String>,
    pub body: String,
    /// Who this message is with. Optional: when it is omitted the recipient ADDRESS is matched against
    /// this tenant's contacts, so an existing caller gets a timeline without changing anything.
    pub contact_id: Option<Uuid>,
}

#[derive(Debug, serde::Deserialize)]
pub struct CreateTemplateRequest {
    pub name: String,
    pub channel: String,
    pub subject: Option<String>,
    pub body: String,
    pub variables: Option<serde_json::Value>,
}

#[derive(Debug, serde::Deserialize)]
pub struct UpdateTemplateRequest {
    pub subject: Option<String>,
    pub body: Option<String>,
    pub variables: Option<serde_json::Value>,
}

/// GET /api/comms/messages — List outbound messages
pub async fn list_messages(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let (page, per_page) = validate_pagination(
        crate::errors::query_i64(&p, "page"),
        crate::errors::query_i64(&p, "per_page"),
    );
    let offset = (page - 1) * per_page;

    let channel = p.get("channel").and_then(|v| v.as_str()).unwrap_or("");

    // A STATUS FILTER (2026-12-10). The console's "Failed email sends" panel asks for exactly the rows a
    // person can act on. Without this the panel could only pull the newest page and filter in the browser,
    // so a failure older than that page stayed invisible — the same silent failure the panel exists to end.
    // An unknown value is REFUSED rather than answered with an empty page, because "no rows" on a delivery
    // panel reads as "nothing failed".
    let status = p.get("status").and_then(|v| v.as_str()).unwrap_or("");
    if !status.is_empty() && !KNOWN_MESSAGE_STATUSES.contains(&status) {
        return Err(AppError::BadRequest(format!(
            "'{status}' is not a message status. Known: {}",
            KNOWN_MESSAGE_STATUSES.join(", ")
        )));
    }

    let msgs = sqlx::query_as::<_, OutboundMessage>(
        "SELECT * FROM outbound_messages
          WHERE tenant_id = $1
            AND ($2 = '' OR channel = $2)
            AND ($3 = '' OR status = $3)
          ORDER BY created_at DESC LIMIT $4 OFFSET $5",
    )
    .bind(tid)
    .bind(channel)
    .bind(status)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&s.db)
    .await?;
    let total: i64 = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT COUNT(*) FROM outbound_messages
          WHERE tenant_id = $1
            AND ($2 = '' OR channel = $2)
            AND ($3 = '' OR status = $3)",
    )
    .bind(tid)
    .bind(channel)
    .bind(status)
    .fetch_one(&s.db)
    .await?
    .unwrap_or(0);

    // THE FAILURE SUMMARY (2026-12-11). The delivery panel and the dashboard both need to know HOW
    // MANY of the failures are permanent before they can say anything useful: a refusal the provider
    // called permanent fails the same way however often it is pressed, so it is a CONFIGURATION or an
    // ADDRESS to fix, not a button to press again. The split is read from the rows' own reason — the
    // `permanent:` prefix is what `DeliveryOutcome::permanent` writes — so the count can never
    // disagree with the sentence printed beside it, and no second classifier has to be kept in step.
    // Only for the email-failure read the panel makes; every other page keeps the shape it had.
    let summary = if status == "failed" && channel == "email" {
        let (failed_total, permanent): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*),
                    COUNT(*) FILTER (WHERE error_message ILIKE 'permanent:%')
               FROM outbound_messages
              WHERE tenant_id = $1 AND channel = 'email' AND status = 'failed'",
        )
        .bind(tid)
        .fetch_one(&s.db)
        .await?;
        Some(json!({
            "total": failed_total,
            "permanent": permanent,
            "retryable": failed_total - permanent,
        }))
    } else {
        None
    };

    Ok(Json(json!({
        "messages": msgs,
        "total": total,
        "page": page,
        "per_page": per_page,
        "summary": summary
    })))
}

/// POST /api/comms/messages — Send a message immediately
pub async fn send(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<SendRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    if !["email", "sms", "whatsapp"].contains(&r.channel.as_str()) {
        return Err(AppError::Validation(
            "channel must be 'email', 'sms', or 'whatsapp'".to_string(),
        ));
    }
    if r.to.is_empty() || r.body.is_empty() {
        return Err(AppError::Validation("to and body are required".to_string()));
    }

    // ── WHO THIS MESSAGE IS WITH ──────────────────────────────────────────────────────────────
    // Measured 2026-10-02: `outbound_messages.contact_id` existed and NOTHING ever wrote it, so 0 of 24
    // rows carried one and a contact could never have a message timeline. The link is recorded here, and
    // derived from the recipient address when the caller does not name a contact — a message sent to a
    // known contact's address belongs on that contact's timeline whether or not the caller remembered.
    let contact_id =
        match r.contact_id {
            Some(id) => {
                // Same ownership rule as everywhere else: an id that is not this tenant's must not attach.
                let ok = sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM contacts WHERE id = $1 AND tenant_id = $2)",
                )
                .bind(id)
                .bind(tid)
                .fetch_one(&s.db)
                .await?;
                if !ok {
                    return Err(AppError::NotFound(format!("Contact {} not found", id)));
                }
                Some(id)
            }
            None => sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
            )
            .bind(tid)
            .bind(&r.to)
            .fetch_optional(&s.db)
            .await?,
        };

    // AN OPTED-OUT CONTACT IS NOT TEXTED (David, 2026-12-31, kanban t_50049ead — the importer's
    // INSTALL.md proof 4). The automation SMS arm already refused a contact whose `sms_opt_in`
    // is not true; this manual door did not read the column at all, so a customer an import
    // brought in marked "do not text" was handed straight to the provider. Refuse an EXPLICIT
    // opt-out only — a contact whose consent was never recorded (NULL) behaves as it always has.
    if r.channel == "sms" {
        if let Some(cid) = contact_id {
            let opted_in: Option<bool> = sqlx::query_scalar(
                "SELECT sms_opt_in FROM contacts WHERE id = $1 AND tenant_id = $2",
            )
            .bind(cid)
            .bind(tid)
            .fetch_optional(&s.db)
            .await?
            .flatten();
            if opted_in == Some(false) {
                return Err(AppError::Validation(
                    "This contact has opted out of texts, so CoreSwift will not text them. \
                     Their consent can be updated on the contact's own record if they ask to hear from you again."
                        .to_string(),
                ));
            }
        }
        // THE SMS CONSENT GATE AT QUEUE TIME (kanban t_d9573c38): the local do-not-text list a
        // STOP wrote, then the shared consent layer's shadow answer. Asked again inside the
        // provider call (`communications::providers::deliver`) — a send is checked twice.
        let purpose =
            crate::consent_layer::purpose_for_sms_class(crate::mail_compliance::CLASS_BULK);
        if let Some(reason) = crate::sms_compliance::gate(&s.db, tid, &r.to, purpose).await {
            return Err(AppError::Validation(reason));
        }
    }

    let msg = sqlx::query_as::<_, OutboundMessage>(
        r#"INSERT INTO outbound_messages (id, tenant_id, contact_id, channel, to_address, subject, body, status)
           VALUES ($1, $2, $3, $4, $5, $6, $7, 'queued') RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(tid)
    .bind(contact_id)
    .bind(&r.channel)
    .bind(&r.to)
    .bind(&r.subject)
    .bind(&r.body)
    .fetch_one(&s.db)
    .await?;

    // Fire-and-forget delivery attempt via configured provider
    let db_clone = s.db.clone();
    let msg_id = msg.id;
    // The message was just created for this tenant, so the value is known here even though the row type
    // allows NULL (a system message has no tenant). Fall back to the request's tenant rather than unwrap.
    let tid = msg
        .tenant_id
        .unwrap_or_else(|| Uuid::parse_str(&c.aid).unwrap_or(tid));
    let ch = r.channel.clone();
    let to = r.to.clone();
    let subj = r.subject.clone();
    let body = r.body.clone();
    crate::tenant_context::spawn_scoped(async move {
        deliver_message(&db_clone, msg_id, tid, &ch, &to, subj, &body).await;
    });

    Ok((StatusCode::CREATED, Json(json!(msg))))
}

/// GET /api/comms/messages/{id} — Get message delivery status
pub async fn get_message(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let msg = sqlx::query_as::<_, OutboundMessage>(
        "SELECT * FROM outbound_messages WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound("Message not found".to_string()))?;
    Ok(Json(json!(msg)))
}

/// GET /api/comms/templates — List message templates
pub async fn list_templates(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // OFFSET/LIMIT ARE ALIASES (asked for 2026-12-31): a caller paging with offset/limit used to get
    // page one for ever, because only page/per_page were read. Whichever pair arrives is honoured.
    let (page, per_page) = validate_pagination(
        crate::errors::query_i64(&p, "page"),
        crate::errors::query_i64(&p, "per_page").or_else(|| crate::errors::query_i64(&p, "limit")),
    );
    let offset = match crate::errors::query_i64(&p, "offset") {
        Some(o) if o >= 0 => o,
        _ => (page - 1) * per_page,
    };

    let templates = sqlx::query_as::<_, MessageTemplate>(
        "SELECT * FROM message_templates WHERE tenant_id = $1 ORDER BY name ASC LIMIT $2 OFFSET $3",
    )
    .bind(tid)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&s.db)
    .await?;

    Ok(Json(
        json!({"templates": templates, "page": page, "per_page": per_page}),
    ))
}

/// POST /api/comms/templates — Create message template
pub async fn create_template(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateTemplateRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if r.name.is_empty() || r.body.is_empty() {
        return Err(AppError::Validation(
            "name and body are required".to_string(),
        ));
    }
    if !["email", "sms", "whatsapp"].contains(&r.channel.as_str()) {
        return Err(AppError::Validation(
            "channel must be 'email', 'sms', or 'whatsapp'".to_string(),
        ));
    }

    let tmpl = sqlx::query_as::<_, MessageTemplate>(
        r#"INSERT INTO message_templates (id, tenant_id, name, channel, subject, body, variables)
           VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(tid)
    .bind(&r.name)
    .bind(&r.channel)
    .bind(&r.subject)
    .bind(&r.body)
    .bind(r.variables.unwrap_or(json!({})))
    .fetch_one(&s.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(tmpl))))
}

/// PATCH /api/comms/templates/{id} — Update template
pub async fn update_template(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateTemplateRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let tmpl = sqlx::query_as::<_, MessageTemplate>(
        r#"UPDATE message_templates SET
            subject = COALESCE($1, subject),
            body = COALESCE($2, body),
            variables = COALESCE($3, variables),
            updated_at = NOW()
           WHERE id = $4 AND tenant_id = $5 RETURNING *"#,
    )
    .bind(&r.subject)
    .bind(&r.body)
    .bind(&r.variables)
    .bind(id)
    .bind(tid)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(json!(tmpl)))
}

/// DELETE /api/comms/templates/{id} — Delete template
pub async fn delete_template(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let deleted = sqlx::query("DELETE FROM message_templates WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tid)
        .execute(&s.db)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound("Template not found".into()));
    }
    Ok(Json(json!({"message": "Template deleted"})))
}

/// Field names that hold a credential inside the communications settings blob.
const SECRET_HINTS: [&str; 6] = [
    "api_key",
    "apikey",
    "password",
    "secret",
    "token",
    "credential",
];

fn is_secret_field(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    SECRET_HINTS.iter().any(|h| n.contains(h))
}

fn mask_secret(value: &str) -> String {
    if value.len() > 6 {
        format!("{}...{}", &value[..3], &value[value.len() - 3..])
    } else {
        "***".to_string()
    }
}

/// Recursively redact secret-looking string values (API responses only).
fn redact_secrets(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if is_secret_field(k) {
                    if let Value::String(s) = v {
                        if !s.is_empty() {
                            let masked = mask_secret(s);
                            *s = masked;
                        }
                    }
                } else {
                    redact_secrets(v);
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                redact_secrets(item);
            }
        }
        _ => {}
    }
}

/// True when an incoming string looks like one of our masked placeholders
/// (`abc...xyz`) rather than a real credential.
fn looks_masked(s: &str) -> bool {
    s == "***" || s.contains("...")
}

/// Keep the stored credential when the client echoes a masked placeholder back
/// (the admin UI pre-fills password inputs from the redacted GET response).
fn keep_stored_secrets(incoming: &mut Value, stored: Option<&Value>) {
    match incoming {
        Value::Object(map) => {
            let stored_obj = stored.and_then(|s| s.as_object());
            for (k, v) in map.iter_mut() {
                if is_secret_field(k) {
                    let echoed_mask = matches!(v, Value::String(s) if looks_masked(s));
                    if echoed_mask {
                        if let Some(prev) = stored_obj.and_then(|o| o.get(k)).cloned() {
                            *v = prev;
                        }
                    }
                } else {
                    keep_stored_secrets(v, stored_obj.and_then(|o| o.get(k)));
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                keep_stored_secrets(item, None);
            }
        }
        _ => {}
    }
}

/// GET /api/comms/providers — Get communication provider config
pub async fn get_providers(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let config = sqlx::query_scalar::<_, Option<serde_json::Value>>(
        "SELECT settings->'communications' FROM tenants WHERE id = $1",
    )
    .bind(tid)
    .fetch_optional(&s.db)
    .await?;
    let mut merged = config.flatten().unwrap_or(json!({
        "email_provider": "mailgun",
        "sms_provider": "telnyx",
        "from_email": null,
        "from_name": null,
        "ai": {
            "providers": {
                "deepseek": null,
                "openai": null,
                "anthropic": null
            }
        }
    }));
    redact_secrets(&mut merged);

    // t_193e2259: say which transport will actually carry this workspace's email, and whether one
    // exists at all. Before this, a workspace with no provider configured looked identical to one
    // that was sending fine, while every message it queued was undeliverable by construction.
    // t_d9d6120a: the answer now comes from the SAME two stores the delivery path resolves from, in
    // the same order, so this surface cannot name a transport the send path would not use.
    let tenant_domain = merged
        .get("mailgun_domain")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let key_present = merged
        .get("mailgun_api_key")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    let tenant_from = merged
        .get("from_email")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    // The settings half only needs PRESENCE here, never the value: `merged` is already redacted,
    // and a display struct is all the transport payload may carry.
    let settings_byok = match (tenant_domain.clone(), key_present) {
        (Some(domain), true) => Some(providers::ByokDisplay {
            domain,
            from: tenant_from,
            source: providers::ByokSource::Settings,
        }),
        _ => None,
    };
    // Layer 2 — the Private Email tab's verified domain, resolved exactly as the send path does it
    // (key unsealed there; a key this deployment cannot open is not an identity), including the rule
    // that the workspace holding CoreSwift's OWN mail domain sends as CoreSwift (kanban t_ac5aac89).
    let platform = super::platform_mail_config::resolved(&s.db)
        .await
        .map(|t| t.mail());
    let owns_platform = settings_byok.is_none()
        && providers::owns_platform_identity(&s.db, tid, platform.as_ref()).await;
    let private_byok = if settings_byok.is_none() && !owns_platform {
        providers::private_byok_for(&s.db, tid, platform.as_ref())
            .await
            .map(|b| b.display())
    } else {
        None
    };
    let byok = settings_byok.or(private_byok);

    let mut out = merged.as_object().cloned().unwrap_or_default();
    // Resolved from the admin-editable platform row FIRST (then the environment), which is the
    // order the delivery path uses — so this surface cannot name a store the send path ignores.
    let mut email_transport = providers::email_transport_status_live(&s.db, byok.as_ref()).await;
    if owns_platform {
        // The panel must say WHY a workspace with sixteen verified domains sends as CoreSwift:
        // otherwise "set a provider domain and key to send from your own domain" reads as a gap.
        email_transport["note"] = json!(
            "this account holds CoreSwift's own mail domain, so its mail sends from the platform identity — that is CoreSwift's own brand, not one of the account's product domains"
        );
    }
    out.insert("email_transport".to_string(), email_transport);
    Ok(Json(Value::Object(out)))
}

/// PATCH /api/comms/providers — Update communication provider config
pub async fn update_providers(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(settings): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let stored = sqlx::query_scalar::<_, Option<serde_json::Value>>(
        "SELECT settings->'communications' FROM tenants WHERE id = $1",
    )
    .bind(tid)
    .fetch_optional(&s.db)
    .await?;
    let mut settings = settings;
    keep_stored_secrets(&mut settings, stored.flatten().as_ref());
    let _ = sqlx::query(
        r#"UPDATE tenants SET settings = jsonb_set(COALESCE(settings, '{}'::jsonb), '{communications}', $1::jsonb), updated_at = NOW() WHERE id = $2"#
    )
    .bind(&settings).bind(tid)
    .execute(&s.db).await?;
    let mut echo = settings.clone();
    redact_secrets(&mut echo);
    Ok(Json(
        json!({"message": "Provider settings updated", "settings": echo}),
    ))
}

/// Deliver a message via the configured provider (Mailgun, SMTP.com, or Telnyx).
/// Loads provider config from tenant settings, calls the API, and updates the message status.
async fn deliver_message(
    db: &PgPool,
    msg_id: Uuid,
    tenant_id: Uuid,
    channel: &str,
    to: &str,
    subject: Option<String>,
    body: &str,
) {
    tracing::info!(msg = %msg_id, channel = %channel, to = %to, "Delivering message via provider");

    // Load the transport (workspace BYOK or the platform's own mail settings) and deliver
    let cfg =
        providers::load_delivery_config(db, msg_id, tenant_id, channel, to, subject, body).await;

    let outcome = providers::deliver(db, &cfg, crate::mail_compliance::CLASS_BULK).await;

    // The ONE recording policy, shared with the worker poll: sent with the provider's message id,
    // a permanent failure, or a transient one requeued with backoff. Two bugs used to live here:
    // `sent_at` was written even for a failure, and `retry_count` never moved.
    match providers::record_attempt(db, msg_id, &outcome).await {
        Ok(record) => tracing::info!(
            msg = %msg_id,
            transport = cfg.transport.as_str(),
            result = ?record,
            "Delivery attempt recorded"
        ),
        Err(e) => {
            tracing::error!(msg = %msg_id, error = %e, "Failed to record the delivery attempt")
        }
    }
}

/// GET /api/contacts/:id/timeline — every message this contact is part of, newest first.
///
/// David's Fluid CRM parity item was "Deal details (calls/emails/notes)". The messages existed and the
/// link column existed; neither was readable against a contact, so there was no timeline to open.
///
/// Matches on `contact_id` OR the recipient address, because rows written before the link was recorded
/// (all of them, as of 2026-10-02) still belong to this contact if the address is the contact's. Without
/// that second arm the timeline would open empty for every message already sent.
pub async fn contact_timeline(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let email = sqlx::query_scalar::<_, Option<String>>(
        "SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or(AppError::NotFound(format!(
        "Contact {} not found",
        contact_id
    )))?;

    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            Option<String>,
            Option<String>,
            String,
            Option<String>,
            chrono::DateTime<chrono::Utc>,
        ),
    >(
        r#"SELECT id, channel, to_address, subject, status, sent_at::text, created_at
             FROM outbound_messages
            WHERE tenant_id = $1
              AND (contact_id = $2 OR ($3::text IS NOT NULL AND lower(to_address) = lower($3)))
            ORDER BY created_at DESC
            LIMIT 200"#,
    )
    .bind(tid)
    .bind(contact_id)
    .bind(&email)
    .fetch_all(&s.db)
    .await?;

    let mut items: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|(id, channel, to, subject, status, sent_at, created_at)| {
            json!({
                "id": id, "kind": "message", "channel": channel,
                "to": to, "subject": subject, "status": status,
                "sent_at": sent_at, "created_at": created_at,
            })
        })
        .collect();

    // THE DAILY CALL LIST (kanban t_60fb3c21): every call result is on the same timeline as the
    // messages — one list, newest first, so "each result appears on the contact timeline" is a
    // read of ONE endpoint. `kind: "call"` is what tells the two apart.
    let calls = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            Option<chrono::NaiveDate>,
            Option<String>,
            String,
            chrono::DateTime<chrono::Utc>,
        ),
    >(
        "SELECT id, outcome, callback_on, note, channel, created_at
           FROM call_results
          WHERE tenant_id = $1 AND contact_id = $2
          ORDER BY created_at DESC LIMIT 100",
    )
    .bind(tid)
    .bind(contact_id)
    .fetch_all(&s.db)
    .await?;
    for (id, outcome, callback_on, note, channel, created_at) in calls {
        items.push(json!({
            "id": id,
            "kind": "call",
            "channel": channel,
            "outcome": outcome,
            "outcome_label": crate::call_list::service::outcome_label(&outcome),
            "callback_on": callback_on,
            "note": note,
            "created_at": created_at,
        }));
    }
    // THE MESSAGE CAP NOTES (kanban t_3381e438): "Held by message cap" (and Dropped / Skipped) are
    // written on this contact's timeline as events; they belong in the same list as messages and
    // calls — `kind: "note"` is what tells them apart.
    let cap_notes = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            String,
            Option<String>,
            chrono::DateTime<chrono::Utc>,
        ),
    >(
        "SELECT id, title, event_type, payload->>'reason', created_at FROM events \
          WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2 \
            AND event_type IN ('message_cap_held', 'message_cap_dropped', 'message_cap_skipped') \
          ORDER BY created_at DESC LIMIT 50",
    )
    .bind(tid)
    .bind(contact_id)
    .fetch_all(&s.db)
    .await?;
    for (id, title, event_type, detail, created_at) in cap_notes {
        items.push(json!({
            "id": id,
            "kind": "note",
            "title": title,
            "event_type": event_type,
            "detail": detail,
            "created_at": created_at,
        }));
    }
    items.sort_by(|a, b| {
        let at = |v: &serde_json::Value| {
            v.get("created_at")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string()
        };
        at(b).cmp(&at(a))
    });

    Ok(Json(
        json!({ "contact_id": contact_id, "count": items.len(), "items": items }),
    ))
}

/// POST /api/comms/messages/:id/retry — put a FAILED email back on the ladder.
///
/// "Dead is only half the feature": a failed send that nobody can retry is a lost message with a
/// receipt. This RESETS the ladder (`retry_count = 0`, `status = 'queued'`, `scheduled_at = now()`)
/// so the worker makes a full, fresh set of attempts — it never "resumes" a row that already spent
/// its budget. Nothing here sends: the update only makes the row claimable again.
///
/// Refusals, each a sentence a person can act on:
///   * `suppressed` — withheld before any provider traffic because the address cannot receive mail.
///     A re-queue would only produce a second identical failure, and the CEO's rule is explicit:
///     a recipient-gate refusal is NOT a provider failure and is never re-queued.
///   * `queued` / `sending` — already waiting or in flight. A second press must not reset the ladder
///     under the worker (that is how a human ends up hammering a provider).
///   * `sent` — nothing to retry; `cancelled` — a person stopped it, so compose again instead.
///   * any channel other than email — the worker drains email only, so a queued text would sit for
///     ever and read as "sent" to nobody.
///
/// The address gate is re-run with the class the worker actually delivers with (`CLASS_BULK`), so a
/// failed row whose address can never receive mail is REFUSED and recorded `suppressed` in the same
/// breath — the status this app already gives such a send — instead of being queued into a bounce.
///
/// The write is ONE conditional statement (`... WHERE status = 'failed'`), so two presses racing
/// each other cannot both win: the loser reads the row's new state and is told what happened.
pub async fn retry_message(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // The row's failure reason can name a customer address, so this is the same door as the log's
    // owner panel and the delivery-job outbox: account admin only.
    if !crate::auth::middleware::is_account_admin(&c.role) {
        return Err(AppError::ForbiddenReason(
            "only an account admin can re-queue a failed message".into(),
        ));
    }

    let row = sqlx::query(
        "SELECT status, channel, COALESCE(to_address, recipient) AS to_addr, automation_domain
           FROM outbound_messages
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await
    .map_err(AppError::Database)?
    .ok_or_else(|| AppError::NotFound("Message not found".into()))?;

    let status: String = row.get("status");
    let channel: Option<String> = row.get("channel");
    let to: Option<String> = row.get("to_addr");
    let stored_automation_domain: Option<String> = row.get("automation_domain");

    if channel.as_deref() != Some("email") {
        return Err(AppError::Validation(
            "only email messages can be re-queued here — text messages are delivered by a \
             different lane."
                .into(),
        ));
    }

    match status.as_str() {
        "queued" => {
            return Err(AppError::Validation(
                "this message is already waiting in the queue — it will go out on its own, and \
                 re-queueing it would reset the retry ladder underneath the mailer."
                    .into(),
            ))
        }
        "sending" => {
            return Err(AppError::Validation(
                "a send for this message is already in progress — reload the log in a moment to \
                 see how it ended."
                    .into(),
            ))
        }
        "sent" => {
            return Err(AppError::Validation(
                "this message was already delivered — there is nothing to re-queue.".into(),
            ))
        }
        "suppressed" => return Err(AppError::Validation(
            "this message was withheld before it reached the mail provider: its address cannot \
                 receive mail, so re-queueing it would only fail again. Correct the address and \
                 send a new message."
                .into(),
        )),
        "cancelled" => return Err(AppError::Validation(
            "this message was cancelled, so it will not be sent. Compose a new message instead."
                .into(),
        )),
        "failed" => {}
        other => {
            return Err(AppError::Validation(format!(
                "this message is '{other}', not a failed send — there is nothing to re-queue."
            )))
        }
    }

    // The same gate the send path runs, so a retry can never queue a send the mailer will refuse a
    // second later. A refusal is RECORDED (the row stops claiming to be a provider failure) and the
    // caller is told in words.
    if let Some(to) = to.as_deref().filter(|t| !t.trim().is_empty()) {
        let mut refusal = providers::address_cannot_receive(to);
        if refusal.is_none() {
            let gate =
                crate::mail_compliance::gate(&s.db, tid, to, crate::mail_compliance::CLASS_BULK)
                    .await;
            refusal = gate.blocked;
        }
        if let Some(reason) = refusal {
            sqlx::query(
                "UPDATE outbound_messages
                    SET status = 'suppressed', error_message = $2, scheduled_at = NULL
                  WHERE id = $1 AND tenant_id = $3 AND status = 'failed'",
            )
            .bind(id)
            .bind(format!("suppressed: {reason}"))
            .bind(tid)
            .execute(&s.db)
            .await
            .map_err(AppError::Database)?;
            tracing::info!(
                msg = %id,
                tenant = %tid,
                "re-queue REFUSED by the address gate; the row is now recorded withheld, not failed"
            );
            return Err(AppError::Validation(format!(
                "not re-queued: {reason} Nothing was sent — the message is now marked withheld \
                 instead of failed."
            )));
        }
    }

    // RE-QUEUE PUTS THE MESSAGE ON THE CURRENT LANE HOST (kanban t_dc28487e). The stored
    // `automation_domain` is the host the row was CREATED for; when the workspace later changes its
    // automation lane host (`tenants.settings->'domains'->'automation'->'host'`) the old host can be
    // a domain that no longer exists at the provider, so a re-queue would 401 again one second
    // after the button said "queued again". Resolve the lane host the row's own base domain would
    // get today — the same value a fresh row for that base receives — and store it. Rows with no
    // automation domain (ordinary sends) are left untouched.
    let refreshed_automation_domain: Option<String> = match stored_automation_domain
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        Some(stored) => {
            let base = providers::automation_base_domain(&s.db, tid, stored).await;
            Some(providers::automation_domain_for(&s.db, tid, &base).await)
        }
        None => None,
    };

    let done = sqlx::query(
        "UPDATE outbound_messages
            SET status = 'queued', retry_count = 0, scheduled_at = now(),
                sent_at = NULL, error_message = NULL,
                automation_domain = COALESCE($3, automation_domain)
          WHERE id = $1 AND tenant_id = $2 AND status = 'failed'",
    )
    .bind(id)
    .bind(tid)
    .bind(refreshed_automation_domain.as_deref())
    .execute(&s.db)
    .await
    .map_err(AppError::Database)?;

    if done.rows_affected() == 0 {
        return Err(AppError::Validation(
            "that message changed while this request was in flight — reload the log and look \
             again."
                .into(),
        ));
    }

    tracing::info!(
        msg = %id,
        tenant = %tid,
        by = %c.sub,
        "outbound message RE-QUEUED from the communications log: retry ladder reset to 0"
    );
    Ok(Json(json!({
        "message": "queued again — the retry ladder is reset, so the mailer will make a fresh set of attempts",
        "id": id,
        "status": "queued",
    })))
}

/// GET /api/comms/templates/{id} — one template by id (asked for 2026-12-31).
///
/// The route carried PATCH and DELETE only, so a single template could not be read at all (405) —
/// which made anything past the first page unreachable. Tenant-scoped like every other read.
pub async fn get_template(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
) -> ApiResult<Json<serde_json::Value>> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let row = sqlx::query_as::<_, MessageTemplate>(
        "SELECT * FROM message_templates WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tid)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound("That template does not exist in this account.".into()))?;
    Ok(Json(serde_json::json!({ "template": row })))
}
