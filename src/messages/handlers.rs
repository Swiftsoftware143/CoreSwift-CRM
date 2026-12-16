//! Message handlers: CRUD + webhook ingest with auto-routing.
//!
//! CS-5: every statement here is written against the columns `cs_messages` actually has
//! (`sender_id -> users`, `recipient_id -> contacts`, `read`, `is_archived`, `metadata`).
//! The previous revision selected and filtered on `sender_name` / `sender_email` / `is_read`
//! / `contact_id`, none of which exist — so `?status=unread` and `?search=` answered a live
//! 500 and every non-empty row failed to decode.

use axum::{
    extract::{Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Extension,
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::models::*;
use crate::auth::models::Claims;
use crate::errors::{validate_pagination, ApiResult, AppError};
use crate::AppState;

/// GET /api/messages — list inbox messages (tenant-scoped).
pub async fn list(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(params): Query<MessageListParams>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let (page, per_page) = validate_pagination(params.page, params.limit);
    let offset = (page - 1) * per_page;

    let status_filter = params.status.unwrap_or_default();
    let search = params.search.unwrap_or_default();

    // Build query dynamically based on filters
    let messages: Vec<Message> = if !search.is_empty() {
        let pattern = format!("%{}%", search);
        sqlx::query_as::<_, Message>(
            r#"SELECT * FROM cs_messages
               WHERE tenant_id = $1
                 AND (subject ILIKE $2 OR body ILIKE $2)
               ORDER BY created_at DESC
               LIMIT $3 OFFSET $4"#,
        )
        .bind(tenant_id)
        .bind(&pattern)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&state.db)
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
    } else {
        match status_filter.as_str() {
            "unread" => sqlx::query_as::<_, Message>(
                r#"SELECT * FROM cs_messages
                       WHERE tenant_id = $1
                         AND COALESCE(read, false) = false
                         AND COALESCE(is_archived, false) = false
                       ORDER BY created_at DESC
                       LIMIT $2 OFFSET $3"#,
            )
            .bind(tenant_id)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&state.db)
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?,
            "archived" => sqlx::query_as::<_, Message>(
                r#"SELECT * FROM cs_messages
                       WHERE tenant_id = $1 AND is_archived = true
                       ORDER BY created_at DESC
                       LIMIT $2 OFFSET $3"#,
            )
            .bind(tenant_id)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&state.db)
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?,
            _ => {
                // "all" — exclude archived
                sqlx::query_as::<_, Message>(
                    r#"SELECT * FROM cs_messages
                       WHERE tenant_id = $1 AND COALESCE(is_archived, false) = false
                       ORDER BY created_at DESC
                       LIMIT $2 OFFSET $3"#,
                )
                .bind(tenant_id)
                .bind(per_page)
                .bind(offset)
                .fetch_all(&state.db)
                .await
                .map_err(|e| AppError::Internal(e.to_string()))?
            }
        }
    };

    Ok(Json(json!({
        "messages": messages,
        "page": page,
        "per_page": per_page,
        "total": messages.len()
    })))
}

/// GET /api/messages/:id — get a single message.
pub async fn get(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(message_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let message =
        sqlx::query_as::<_, Message>("SELECT * FROM cs_messages WHERE id = $1 AND tenant_id = $2")
            .bind(message_id)
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?
            .ok_or(AppError::NotFound("Message not found".into()))?;

    Ok(Json(json!({ "message": message })))
}

/// POST /api/messages — create a message manually.
pub async fn create(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(payload): Json<CreateMessageRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    // The sender is the logged-in team member. `sub` is resolved through `users` so a
    // subject that is not a user id becomes NULL instead of an FK violation.
    let sender_id: Option<Uuid> = Uuid::parse_str(&claims.sub).ok();

    // The free-form sender details live in `metadata` — the table has no columns for them.
    // SCRUBBED, not refused (the house rule in `security::free_text`): a NUL cannot be stored in a
    // text column or inside a jsonb string, so one invisible byte used to lose the whole message.
    // Measured live 2026-11-27 on this app's running binary (probe identity, `x-swift-harness`): the
    // same POST with a clean `sender_name` answered 201, with U+0000 in `sender_name` — or in
    // `body` — answered 500 `{"code":500,"error":true,"message":"Internal server error"}`.
    let metadata = crate::security::free_text::strip_nul_json(&json!({
        "sender_name": payload.sender_name,
        "sender_email": payload.sender_email,
        "sender_phone": payload.sender_phone,
        "source": "manual",
    }));
    let subject = crate::security::free_text::nul_free(payload.subject.clone());
    let body = crate::security::free_text::strip_nul(&payload.body);

    let message = sqlx::query_as::<_, Message>(
        r#"INSERT INTO cs_messages
             (tenant_id, sender_id, recipient_id, subject, body, channel, direction, status, read, metadata)
           VALUES ($1, (SELECT id FROM users WHERE id = $2::uuid), $3, $4, $5,
                   'manual', 'outbound', 'new', false, $6)
           RETURNING *"#,
    )
    .bind(tenant_id)
    .bind(sender_id)
    .bind(payload.contact_id)
    .bind(&subject)
    .bind(&body)
    .bind(&metadata)
    .fetch_one(&state.db)
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?;

    // One notice per active seat for the new message (kanban t_645cef1c). A manual message is
    // written by a team member, so the writer themselves is not notified.
    let sender_label = payload.sender_name.trim().to_string();
    let from_label = if !sender_label.is_empty() {
        sender_label
    } else if let Some(email) = payload
        .sender_email
        .clone()
        .filter(|s| !s.trim().is_empty())
    {
        email
    } else if let Some(uid) = sender_id {
        sqlx::query_scalar::<_, String>("SELECT name FROM users WHERE id = $1")
            .bind(uid)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "a teammate".to_string())
    } else {
        "a teammate".to_string()
    };
    crate::notifications::fanout::message_received(
        state.db.clone(),
        tenant_id,
        subject.as_deref().unwrap_or(""),
        &from_label,
        "manual",
        sender_id,
    );

    Ok((StatusCode::CREATED, Json(json!({ "message": message }))))
}

/// PUT /api/messages/:id — update read/archive status.
pub async fn update(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(message_id): Path<Uuid>,
    Json(payload): Json<UpdateMessageRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let message = sqlx::query_as::<_, Message>(
        r#"UPDATE cs_messages
           SET read = COALESCE($3, read),
               is_archived = COALESCE($4, is_archived),
               updated_at = NOW()
           WHERE id = $1 AND tenant_id = $2
           RETURNING *"#,
    )
    .bind(message_id)
    .bind(tenant_id)
    .bind(payload.is_read)
    .bind(payload.is_archived)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
    .ok_or(AppError::NotFound("Message not found".into()))?;

    Ok(Json(json!({ "message": message })))
}

/// DELETE /api/messages/:id — delete a message.
pub async fn delete(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(message_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let result = sqlx::query("DELETE FROM cs_messages WHERE id = $1 AND tenant_id = $2")
        .bind(message_id)
        .bind(tenant_id)
        .execute(&state.db)
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Message not found".into()));
    }

    Ok(Json(json!({ "deleted": true })))
}

/// POST /api/messages/webhook — receive messages from the MD/IS fleet apps.
///
/// Credential: `x-internal-key` == `INTERNAL_SYNC_KEY`, verified here AND at the boundary
/// (`auth::route_policy::INTERNAL_ROUTES`). Fail closed when this deployment has no key configured,
/// so an unset key can never authenticate an empty header. Before kanban t_36cf12d0 this route took
/// no credential at all and an anonymous caller could write a `cs_messages` row into any tenant.
pub async fn webhook_receive(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<WebhookMessagePayload>,
) -> impl IntoResponse {
    let presented = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let expected = state.config.internal_sync_key.as_str();
    if expected.is_empty() || presented != expected {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "unauthorized" })),
        )
            .into_response();
    }

    let source = payload
        .source
        .clone()
        .unwrap_or_else(|| "unknown".to_string());

    // Determine which tenant this message belongs to.
    // For now, use the sender_email to look up the tenant.
    // In production, this would be a more robust mapping.
    let tenant_id = if let Some(ref email) = payload.sender_email {
        // Try to find a contact with this email, use their tenant
        sqlx::query_scalar::<_, Uuid>(
            "SELECT tenant_id FROM contacts WHERE email = $1 AND is_active = true LIMIT 1",
        )
        .bind(email)
        .fetch_one(&state.db)
        .await
        .ok()
    } else {
        None
    };

    // If no tenant found by email, use the first non-admin tenant
    let tenant_id = match tenant_id {
        Some(id) => id,
        None => {
            match sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM tenants WHERE slug NOT IN ('admin','super_admin') LIMIT 1",
            )
            .fetch_one(&state.db)
            .await
            {
                Ok(id) => id,
                Err(_) => {
                    return Json(json!({
                        "ok": false,
                        "error": "No tenant found for webhook message"
                    }))
                    .into_response();
                }
            }
        }
    };

    // Try to find or create a contact for this sender
    let contact_id = if let Some(ref email) = payload.sender_email {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM contacts WHERE email = $1 AND tenant_id = $2 AND is_active = true LIMIT 1",
        )
        .bind(email)
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await
        .ok()
    } else {
        None
    };

    // The sender details have no columns on `cs_messages`; keep them in `metadata`.
    // SCRUBBED for the same reason as the manual door: a NUL in the body, the subject or any metadata
    // string fails the whole INSERT (`invalid byte sequence for encoding "UTF8": 0x00` /
    // `unsupported Unicode escape sequence`), so one invisible byte from a peer app would silently
    // drop a customer's inbound message.
    let metadata: Value = crate::security::free_text::strip_nul_json(&json!({
        "sender_name": payload.sender_name,
        "sender_email": payload.sender_email,
        "sender_phone": payload.sender_phone,
        "source": source,
        "source_id": payload.source_id,
    }));
    let subject = crate::security::free_text::nul_free(payload.subject.clone());
    let body = crate::security::free_text::strip_nul(&payload.body);

    // Insert the message. `recipient_id` is the contact on the other side of the thread
    // (FK -> contacts); an inbound webhook message has no tenant user as its sender.
    let result = sqlx::query_as::<_, Message>(
        r#"INSERT INTO cs_messages
             (tenant_id, recipient_id, subject, body, channel, direction, status, read, metadata)
           VALUES ($1, (SELECT id FROM contacts WHERE id = $2::uuid), $3, $4,
                   'webhook', 'inbound', 'new', false, $5)
           RETURNING *"#,
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(&subject)
    .bind(&body)
    .bind(&metadata)
    .fetch_one(&state.db)
    .await;

    match result {
        Ok(msg) => {
            let from_label = if !payload.sender_name.trim().is_empty() {
                payload.sender_name.clone()
            } else {
                payload.sender_email.clone().unwrap_or_default()
            };
            crate::notifications::fanout::message_received(
                state.db.clone(),
                tenant_id,
                subject.as_deref().unwrap_or(""),
                &from_label,
                "webhook",
                None,
            );
            Json(json!({ "ok": true, "message_id": msg.id })).into_response()
        }
        Err(e) => Json(json!({
            "ok": false,
            "error": format!("Failed to store message: {}", e)
        }))
        .into_response(),
    }
}
