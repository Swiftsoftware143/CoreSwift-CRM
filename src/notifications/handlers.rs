use crate::auth::models::Claims;
use crate::errors::{validate_pagination, ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::{json, Value};
use uuid::Uuid;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
pub struct Notification {
    pub id: Uuid,
    pub tenant_id: Uuid,
    /// `notifications.user_id` is NULLABLE, but every list statement filters `user_id = $2` with a
    /// bind that is never NULL, so a row this struct decodes always carries one.
    pub user_id: Uuid,
    /// The feed's sentence. `message` is NULLABLE and the send-failure alert writer originally named
    /// only `title`/`body`, so the SELECT coalesces: `message`, else the alert's `body`, else the NOT
    /// NULL `title`. Without it ONE null row 500s the whole list (t_6dcb0d23: the operator's feed was
    /// a hard `Database error` while the one alert it held — "3 messages could not be sent" — was
    /// exactly the thing they needed to read).
    pub message: String,
    pub read: bool,
    /// `created_at` is NULLABLE with DEFAULT now(). No writer produces the NULL today, but
    /// `ORDER BY created_at DESC` puts one first, so it decodes as data instead of failing the list.
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    /// What the notice is ABOUT, for the surface that renders it. A support notice carries
    /// `{ticket_id, ticket_number}` (written by `helpdesk::notify`), and until this field existed the
    /// feed could only print the sentence "open ticket #12" and offer no way to do it — the caller had
    /// to leave Notifications and find the ticket by number. The feed emits `{}` for a row written
    /// before the column or without metadata, so the client always decodes an object.
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
pub struct NotificationRule {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub trigger_event: String,
    pub action: String,
    pub template_id: Option<Uuid>,
    pub target_entity: Option<String>,
    pub config: serde_json::Value,
    pub is_active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CreateRuleRequest {
    pub trigger_event: String,
    pub action: String,
    pub template_id: Option<Uuid>,
    pub target_entity: Option<String>,
    pub config: Option<serde_json::Value>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct UpdateRuleRequest {
    pub trigger_event: Option<String>,
    pub action: Option<String>,
    pub template_id: Option<Uuid>,
    pub target_entity: Option<String>,
    pub config: Option<serde_json::Value>,
    pub is_active: Option<bool>,
}

/// GET /api/notifications
pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    let (page, per_page) = validate_pagination(
        p.get("page").and_then(|v| v.as_i64()),
        p.get("per_page").and_then(|v| v.as_i64()),
    );
    let offset = (page - 1) * per_page;

    let read_filter = p.get("read").and_then(|v| v.as_str());

    let (notifications, total) = match read_filter {
        Some("true") => {
            // t_6dcb0d23: this was `SELECT *` into a `message: String` field, so a NULL message
            // (the alert writer's own rows) failed the decode and 500'd the entire feed. A `SELECT *`
            // cannot carry the coalesce — two columns named `message`, and sqlx takes the raw first.
            let n = sqlx::query_as::<_, Notification>(
                "SELECT id, tenant_id, user_id, COALESCE(message, body, title, '') AS message, read, created_at, COALESCE(metadata, '{}'::jsonb) AS metadata \
                 FROM notifications WHERE tenant_id=$1 AND user_id=$2 AND read=true ORDER BY created_at DESC LIMIT $3 OFFSET $4",
            )
            .bind(tid)
            .bind(uid)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&s.db)
            .await?;
            let t: i64 = sqlx::query_scalar::<_, Option<i64>>("SELECT COUNT(*) FROM notifications WHERE tenant_id=$1 AND user_id=$2 AND read=true")
                .bind(tid).bind(uid).fetch_one(&s.db).await?.unwrap_or(0);
            (n, t)
        }
        Some("false") => {
            let n = sqlx::query_as::<_, Notification>(
                "SELECT id, tenant_id, user_id, COALESCE(message, body, title, '') AS message, read, created_at, COALESCE(metadata, '{}'::jsonb) AS metadata \
                 FROM notifications WHERE tenant_id=$1 AND user_id=$2 AND read=false ORDER BY created_at DESC LIMIT $3 OFFSET $4",
            )
            .bind(tid)
            .bind(uid)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&s.db)
            .await?;
            let t: i64 = sqlx::query_scalar::<_, Option<i64>>("SELECT COUNT(*) FROM notifications WHERE tenant_id=$1 AND user_id=$2 AND read=false")
                .bind(tid).bind(uid).fetch_one(&s.db).await?.unwrap_or(0);
            (n, t)
        }
        _ => {
            let n = sqlx::query_as::<_, Notification>(
                "SELECT id, tenant_id, user_id, COALESCE(message, body, title, '') AS message, read, created_at, COALESCE(metadata, '{}'::jsonb) AS metadata \
                 FROM notifications WHERE tenant_id=$1 AND user_id=$2 ORDER BY created_at DESC LIMIT $3 OFFSET $4",
            )
            .bind(tid)
            .bind(uid)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&s.db)
            .await?;
            let t: i64 = sqlx::query_scalar::<_, Option<i64>>(
                "SELECT COUNT(*) FROM notifications WHERE tenant_id=$1 AND user_id=$2",
            )
            .bind(tid)
            .bind(uid)
            .fetch_one(&s.db)
            .await?
            .unwrap_or(0);
            (n, t)
        }
    };

    Ok(Json(
        json!({"notifications": notifications, "total": total, "page": page, "per_page": per_page}),
    ))
}

/// POST /api/notifications/{id}/read
pub async fn mark_read(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    sqlx::query("UPDATE notifications SET read=true WHERE id=$1 AND tenant_id=$2 AND user_id=$3")
        .bind(id)
        .bind(tid)
        .bind(uid)
        .execute(&s.db)
        .await?;
    Ok(Json(json!({"message": "Marked as read"})))
}

/// POST /api/notifications/read-all
pub async fn mark_all_read(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    sqlx::query(
        "UPDATE notifications SET read=true WHERE tenant_id=$1 AND user_id=$2 AND read=false",
    )
    .bind(tid)
    .bind(uid)
    .execute(&s.db)
    .await?;
    Ok(Json(json!({"message": "All marked as read"})))
}

/// GET /api/notifications/unread-count
pub async fn unread_count(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    let count: i64 = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT COUNT(*) FROM notifications WHERE tenant_id=$1 AND user_id=$2 AND read=false",
    )
    .bind(tid)
    .bind(uid)
    .fetch_one(&s.db)
    .await?
    .unwrap_or(0);
    Ok(Json(json!({"unread_count": count})))
}

// ── Notification Rules CRUD ──────────────────────────────────────────────

/// GET /api/notifications/rules — List notification rules
pub async fn list_rules(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let rules = sqlx::query_as::<_, NotificationRule>(
        "SELECT * FROM notification_rules WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(tid)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({"rules": rules})))
}

/// POST /api/notifications/rules — Create a notification rule
pub async fn create_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateRuleRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    if r.trigger_event.is_empty() || r.action.is_empty() {
        return Err(AppError::Validation(
            "trigger_event and action are required".to_string(),
        ));
    }

    let valid_actions = ["send_email", "send_sms", "send_whatsapp", "in_app"];
    if !valid_actions.contains(&r.action.as_str()) {
        return Err(AppError::Validation(
            "action must be one of: send_email, send_sms, send_whatsapp, in_app".to_string(),
        ));
    }

    let rule = sqlx::query_as::<_, NotificationRule>(
        // `notification_rules` carries TWO generations of the same idea: the original `event_type`
        // (NOT NULL, no default) and the newer `trigger_event`/`action`. The INSERT only ever wrote
        // the new pair, so EVERY create violated the old NOT NULL and answered 500 "Database error" —
        // measured 2026-11-21: `POST /api/notifications/rules` had never succeeded for anyone, which is
        // why the rules list was empty everywhere and no screen could be built on top of it. Writing
        // both keeps the constraint satisfied and any legacy reader honest.
        r#"INSERT INTO notification_rules (id, tenant_id, event_type, trigger_event, action, template_id, target_entity, config, is_active)
           VALUES ($1, $2, $3, $3, $4, $5, $6, $7, $8) RETURNING *"#
    )
    .bind(Uuid::new_v4())
    .bind(tid)
    .bind(&r.trigger_event)
    .bind(&r.action)
    .bind(r.template_id)
    .bind(&r.target_entity)
    .bind(r.config.unwrap_or(json!({})))
    .bind(r.is_active.unwrap_or(true))
    .fetch_one(&s.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(rule))))
}

/// PATCH /api/notifications/rules/{id} — Update a rule
pub async fn update_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateRuleRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let rule = sqlx::query_as::<_, NotificationRule>(
        r#"UPDATE notification_rules SET
            event_type    = COALESCE($1, event_type),
            trigger_event = COALESCE($1, trigger_event),
            action = COALESCE($2, action),
            template_id = COALESCE($3, template_id),
            target_entity = COALESCE($4, target_entity),
            config = COALESCE($5, config),
            is_active = COALESCE($6, is_active),
            updated_at = NOW()
           WHERE id = $7 AND tenant_id = $8 RETURNING *"#,
    )
    .bind(&r.trigger_event)
    .bind(&r.action)
    .bind(r.template_id)
    .bind(&r.target_entity)
    .bind(r.config)
    .bind(r.is_active)
    .bind(id)
    .bind(tid)
    .fetch_one(&s.db)
    .await?;

    Ok(Json(json!(rule)))
}

/// DELETE /api/notifications/rules/{id} — Delete a rule
pub async fn delete_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let deleted = sqlx::query("DELETE FROM notification_rules WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tid)
        .execute(&s.db)
        .await?;
    // 404 for a row this account does not own, same as it does not exist (kanban t_161fffd5).
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound("Rule not found".into()));
    }
    Ok(Json(json!({"message": "Rule deleted"})))
}

/// GET /api/notifications/queue — List notification queue items
pub async fn list_queue(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(p): Query<Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let (page, per_page) = validate_pagination(
        p.get("page").and_then(|v| v.as_i64()),
        p.get("per_page").and_then(|v| v.as_i64()),
    );
    let offset = (page - 1) * per_page;

    let status_filter = p.get("status").and_then(|v| v.as_str()).unwrap_or("");

    #[derive(Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow)]
    struct NQueueItem {
        id: Uuid,
        tenant_id: Uuid,
        channel: String,
        to_address: Option<String>,
        subject: Option<String>,
        body: String,
        status: String,
        error_message: Option<String>,
        sent_at: Option<chrono::DateTime<chrono::Utc>>,
        created_at: chrono::DateTime<chrono::Utc>,
    }

    // The struct above used to carry a `rule_id: Option<Uuid>` field and both statements read
    // `SELECT *`. `notification_queue` has never had a `rule_id` column (nothing in this repo
    // writes or reads one; the FK-ish column here is `template_id`), so the field was a decode
    // that could only ever fail: with 0 rows the endpoint answered `200 []` and the first queue
    // item made it 500 with "Database error" (proven live, t_5d7f823e). The field is gone and
    // the column list is explicit, so what the SELECT returns and what the struct needs are the
    // same thing by construction.
    let rows: Vec<NQueueItem> = if !status_filter.is_empty() {
        sqlx::query_as::<_, NQueueItem>(
            "SELECT id, tenant_id, channel, to_address, subject, body, status, error_message, sent_at, created_at FROM notification_queue WHERE tenant_id = $1 AND status = $2 ORDER BY created_at DESC LIMIT $3 OFFSET $4"
        ).bind(tid).bind(status_filter).bind(per_page).bind(offset).fetch_all(&s.db).await?
    } else {
        sqlx::query_as::<_, NQueueItem>(
            "SELECT id, tenant_id, channel, to_address, subject, body, status, error_message, sent_at, created_at FROM notification_queue WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT $2 OFFSET $3"
        ).bind(tid).bind(per_page).bind(offset).fetch_all(&s.db).await?
    };

    // A row that cannot serialise must not be silently replaced by `null` in the list (the old
    // `serde_json::to_value(i).unwrap_or_default()`): it is logged and left out, so the list
    // stays well-formed and the failure is visible in the logs.
    let items: Vec<serde_json::Value> = rows
        .into_iter()
        .filter_map(|i| match serde_json::to_value(&i) {
            Ok(v) => Some(v),
            Err(e) => {
                tracing::error!(
                    item_id = %i.id,
                    tenant = %i.tenant_id,
                    error = %e,
                    "notification queue: item could not be serialised and was dropped from the list"
                );
                None
            }
        })
        .collect();

    Ok(Json(
        json!({"items": items, "page": page, "per_page": per_page}),
    ))
}

/// POST /api/notifications/queue — Queue a notification to be sent
pub async fn enqueue_notification(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let channel = body
        .get("channel")
        .and_then(|v| v.as_str())
        .unwrap_or("email");
    let to_address = body.get("to").and_then(|v| v.as_str()).unwrap_or("");
    let subject = body.get("subject").and_then(|v| v.as_str());
    let body_text = body.get("body").and_then(|v| v.as_str()).unwrap_or("");

    if to_address.is_empty() || body_text.is_empty() {
        return Err(AppError::Validation("to and body are required".to_string()));
    }

    // PLAN GATE on the CHANNEL (migration 114, kanban t_9b2e0c3e). The plan table sells
    // "Pro basic (in-app + email) / Enterprise omnichannel (+ SMS + WhatsApp)", and until now this
    // route queued EVERY channel on every plan — measured live: a free tenant got 201 for email,
    // sms, whatsapp and in_app. One boolean feature per channel, so the refusal NAMES the channel
    // that is refused and reads as an upgrade (402), never as a malformed request (400).
    // Reads (`GET /`, `/unread-count`) are deliberately NOT gated — they are not a sold capability.
    let (channel_key, channel_label) = match channel {
        "in_app" => (crate::features::NOTIF_IN_APP_KEY, "In-app notifications"),
        "email" | "send_email" => (crate::features::NOTIF_EMAIL_KEY, "Email notifications"),
        "sms" | "send_sms" => (crate::features::NOTIF_SMS_KEY, "SMS notifications"),
        "whatsapp" | "send_whatsapp" => (
            crate::features::NOTIF_WHATSAPP_KEY,
            "WhatsApp notifications",
        ),
        other => {
            return Err(AppError::Validation(format!(
                "channel must be one of: in_app, email, sms, whatsapp (got '{other}')"
            )))
        }
    };
    crate::features::enforce_feature_flag(&s.db, tid, channel_key, channel_label).await?;

    let item = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO notification_queue (id, tenant_id, channel, to_address, subject, body, status)
           VALUES ($1, $2, $3, $4, $5, $6, 'queued') RETURNING id"#
    )
    .bind(Uuid::new_v4())
    .bind(tid)
    .bind(channel)
    .bind(to_address)
    .bind(subject)
    .bind(body_text)
    .fetch_one(&s.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({"id": item, "status": "queued"})),
    ))
}

// ── Push notification devices, preferences (kanban t_645cef1c) ───────────────────────────────
//
// These routes are the phone's half of the push pipeline (CoreSwift-Mobile):
//
//   POST   /api/notifications/devices             register this phone's Expo push token
//   GET    /api/notifications/devices             the caller's own phones and their active flag
//   DELETE /api/notifications/devices             unregister on sign-out / company switch
//   POST   /api/notifications/devices/unregister  same, for clients that cannot send a DELETE body
//   GET    /api/notifications/preferences         the caller's own switches + quiet hours
//   PUT    /api/notifications/preferences         save them (server-side, follows the person)
//
// Every row is keyed by the CALLER'S OWN tenant and user from the session claims — a signed-in
// person can only register/unregister a device for themselves and only read/save their own
// preferences. There is no user id in any of these bodies.

#[derive(Debug, Clone, serde::Serialize, sqlx::FromRow)]
pub struct NotificationDevice {
    pub id: Uuid,
    pub platform: String,
    pub device_name: Option<String>,
    pub is_active: bool,
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct RegisterDeviceRequest {
    pub token: String,
    pub platform: Option<String>,
    pub device_name: Option<String>,
}

/// An Expo push token: `ExponentPushToken[…]` (classic) or `ExpoPushToken[…]` (current). The
/// phone only ever uploads the value `getExpoPushTokenAsync()` returned; anything else is refused
/// with a sentence so it is never stored as an undeliverable device.
fn valid_expo_token(token: &str) -> bool {
    let t = token.trim();
    (t.starts_with("ExponentPushToken[") || t.starts_with("ExpoPushToken["))
        && t.ends_with(']')
        && t.len() >= 20
        && t.len() <= 512
        && !t.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn device_name_clean(raw: Option<&str>) -> Option<String> {
    let v = raw?.trim();
    if v.is_empty() {
        return None;
    }
    Some(v.chars().take(120).collect())
}

/// POST /api/notifications/devices — register (or refresh) this phone's push token for the caller.
///
/// `notification_devices.token` is globally unique: one physical phone belongs to ONE person at a
/// time. A re-register after signing into another account MOVES the row to the caller (and turns
/// it active again), so the previous person's notices can never arrive on that phone. Reading or
/// writing by token is inherently cross-tenant, so this ONE write runs in the service scope —
/// with both the tenant and the user taken from the caller's own session claims, never the body.
pub async fn register_device(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<RegisterDeviceRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    let token = req.token.trim().to_string();
    if !valid_expo_token(&token) {
        return Err(AppError::Validation(
            "token must be the Expo push token from the phone (ExponentPushToken[...])".to_string(),
        ));
    }
    let platform = req
        .platform
        .as_deref()
        .unwrap_or("android")
        .trim()
        .to_ascii_lowercase();
    if !matches!(platform.as_str(), "android" | "ios" | "web") {
        return Err(AppError::Validation(
            "platform must be one of: android, ios, web".to_string(),
        ));
    }
    let device_name = device_name_clean(req.device_name.as_deref());
    let db = s.db.clone();
    let token_for_lookup = token.clone();
    let platform_for_write = platform.clone();
    let device = crate::tenant_context::service(async move {
        let mut tx = db.begin().await?;
        // A phone belongs to ONE user at a time: signing into another account moves it. The
        // previous tenant's row for this exact token is removed in the SAME transaction (token
        // keys are per-tenant, so this delete is the cross-tenant half of the move).
        sqlx::query("DELETE FROM notification_devices WHERE token = $1 AND tenant_id <> $2")
            .bind(&token_for_lookup)
            .bind(tid)
            .execute(&mut *tx)
            .await?;
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM notification_devices WHERE tenant_id = $1 AND token = $2",
        )
        .bind(tid)
        .bind(&token_for_lookup)
        .fetch_optional(&mut *tx)
        .await?;
        let row: NotificationDevice = match existing {
            Some(id) => {
                sqlx::query_as::<_, NotificationDevice>(
                    "UPDATE notification_devices \
                        SET user_id = $3, platform = $4, device_name = $5, \
                            deactivated_at = NULL, last_seen_at = now(), updated_at = now() \
                      WHERE id = $1 AND tenant_id = $2 \
                      RETURNING id, platform, device_name, (deactivated_at IS NULL) AS is_active, \
                                last_seen_at, created_at",
                )
                .bind(id)
                .bind(tid)
                .bind(uid)
                .bind(&platform_for_write)
                .bind(&device_name)
                .fetch_one(&mut *tx)
                .await?
            }
            None => {
                sqlx::query_as::<_, NotificationDevice>(
                    "INSERT INTO notification_devices (id, tenant_id, user_id, token, platform, device_name) \
                     VALUES ($1, $2, $3, $4, $5, $6) \
                     RETURNING id, platform, device_name, (deactivated_at IS NULL) AS is_active, \
                               last_seen_at, created_at",
                )
                .bind(Uuid::new_v4())
                .bind(tid)
                .bind(uid)
                .bind(&token_for_lookup)
                .bind(&platform_for_write)
                .bind(&device_name)
                .fetch_one(&mut *tx)
                .await?
            }
        };
        tx.commit().await?;
        Ok::<NotificationDevice, AppError>(row)
    })
    .await?;
    Ok(Json(json!({ "device": device })))
}

/// GET /api/notifications/devices — the caller's own phones (active and inactive).
pub async fn list_devices(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    let devices: Vec<NotificationDevice> = sqlx::query_as(
        "SELECT id, platform, device_name, (deactivated_at IS NULL) AS is_active, \
                last_seen_at, created_at \
           FROM notification_devices \
          WHERE tenant_id = $1 AND user_id = $2 \
          ORDER BY last_seen_at DESC",
    )
    .bind(tid)
    .bind(uid)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(json!({ "devices": devices })))
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct UnregisterDeviceRequest {
    pub id: Option<String>,
    pub token: Option<String>,
}

/// DELETE /api/notifications/devices (and POST …/devices/unregister) — this phone stops receiving
/// pushes for the caller: used on sign-out and on a company switch. Only the caller's own device
/// can be deactivated; an id/token belonging to someone else answers 404 (never confirms it).
pub async fn unregister_device(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<UnregisterDeviceRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    let affected = if let Some(id) = req.id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        let did = Uuid::parse_str(id)
            .map_err(|_| AppError::Validation("id must be a device id".to_string()))?;
        sqlx::query(
            "UPDATE notification_devices \
                SET deactivated_at = COALESCE(deactivated_at, now()), updated_at = now() \
              WHERE id = $1 AND tenant_id = $2 AND user_id = $3",
        )
        .bind(did)
        .bind(tid)
        .bind(uid)
        .execute(&s.db)
        .await?
        .rows_affected()
    } else if let Some(token) = req
        .token
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        sqlx::query(
            "UPDATE notification_devices \
                SET deactivated_at = COALESCE(deactivated_at, now()), updated_at = now() \
              WHERE token = $1 AND tenant_id = $2 AND user_id = $3",
        )
        .bind(token)
        .bind(tid)
        .bind(uid)
        .execute(&s.db)
        .await?
        .rows_affected()
    } else {
        return Err(AppError::Validation(
            "send the device id or the push token to unregister".to_string(),
        ));
    };
    if affected == 0 {
        return Err(AppError::NotFound(
            "No registered device of yours matches that id or token.".to_string(),
        ));
    }
    Ok(Json(json!({ "deactivated": true })))
}

/// One switch per push type the server sends, in the phone's order, with the plain-words label.
fn preferences_json(prefs: &super::push::PushPrefs) -> Value {
    let types: Vec<Value> = super::push::PUSH_TYPES
        .iter()
        .map(|(key, label)| {
            json!({
                "key": key,
                "label": label,
                "enabled": prefs.type_enabled(key),
            })
        })
        .collect();
    json!({
        "types": types,
        "quiet_hours": {
            "enabled": prefs.quiet_hours_enabled,
            "start": prefs.quiet_start,
            "end": prefs.quiet_end,
            "timezone": prefs.timezone,
        }
    })
}

/// GET /api/notifications/preferences — the caller's own switches and quiet hours. A person who
/// has never saved gets every switch ON and quiet hours off (the defaults are the answer, not a 404).
pub async fn get_preferences(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    let prefs = super::push::load_prefs(&s.db, tid, uid).await;
    Ok(Json(preferences_json(&prefs)))
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct QuietHoursRequest {
    pub enabled: Option<bool>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub timezone: Option<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct SavePreferencesRequest {
    pub types: Option<serde_json::Map<String, Value>>,
    pub quiet_hours: Option<QuietHoursRequest>,
}

fn hhmm_ok(raw: &str) -> bool {
    let Some((h, m)) = raw.trim().split_once(':') else {
        return false;
    };
    if h.len() != 2 || m.len() != 2 {
        return false;
    }
    matches!((h.parse::<u32>(), m.parse::<u32>()), (Ok(hh), Ok(mm)) if hh <= 23 && mm <= 59)
}

/// PUT /api/notifications/preferences — save the caller's own switches + quiet hours.
///
/// Only known type keys are accepted (a typo is a 400 sentence, not a silently ignored switch),
/// a quiet-hours window must be two HH:MM times, and the time zone must be a real IANA name
/// (`America/New_York`). The choices live server-side per (tenant, user), so a new phone reads
/// the same answers.
pub async fn save_preferences(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<SavePreferencesRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let uid = Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)?;
    let current = super::push::load_prefs(&s.db, tid, uid).await;

    let mut merged = current.clone();
    if let Some(incoming) = req.types {
        for (key, value) in incoming {
            let Some(flag) = value.as_bool() else {
                return Err(AppError::Validation(format!(
                    "type '{key}' must be true or false"
                )));
            };
            if !merged.set_enabled(&key, flag) {
                let allowed: Vec<&str> = super::push::PUSH_TYPES.iter().map(|(k, _)| *k).collect();
                return Err(AppError::Validation(format!(
                    "unknown notification type '{key}' — allowed: {}",
                    allowed.join(", ")
                )));
            }
        }
    }

    if let Some(qh) = req.quiet_hours {
        if let Some(enabled) = qh.enabled {
            merged.quiet_hours_enabled = enabled;
        }
        if let Some(start) = qh.start {
            let v = start.trim().to_string();
            if !hhmm_ok(&v) {
                return Err(AppError::Validation(
                    "quiet hours start must be HH:MM (24-hour), e.g. 22:00".to_string(),
                ));
            }
            merged.quiet_start = Some(v);
        }
        if let Some(end) = qh.end {
            let v = end.trim().to_string();
            if !hhmm_ok(&v) {
                return Err(AppError::Validation(
                    "quiet hours end must be HH:MM (24-hour), e.g. 07:00".to_string(),
                ));
            }
            merged.quiet_end = Some(v);
        }
        if let Some(tz) = qh.timezone {
            let v = tz.trim().to_string();
            if !v.is_empty() {
                if v.parse::<chrono_tz::Tz>().is_err() {
                    return Err(AppError::Validation(
                        "timezone must be an IANA name such as America/New_York".to_string(),
                    ));
                }
                merged.timezone = v;
            }
        }
    }
    if merged.quiet_hours_enabled && (merged.quiet_start.is_none() || merged.quiet_end.is_none()) {
        return Err(AppError::Validation(
            "quiet hours need both a start and an end time (HH:MM) to be switched on".to_string(),
        ));
    }

    sqlx::query(
        "INSERT INTO notification_preferences \
           (tenant_id, user_id, due_task, new_lead, deal, message, support_ticket, info, \
            quiet_hours_enabled, quiet_start, quiet_end, timezone, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now(), now()) \
         ON CONFLICT (tenant_id, user_id) DO UPDATE \
           SET due_task = EXCLUDED.due_task, \
               new_lead = EXCLUDED.new_lead, \
               deal = EXCLUDED.deal, \
               message = EXCLUDED.message, \
               support_ticket = EXCLUDED.support_ticket, \
               info = EXCLUDED.info, \
               quiet_hours_enabled = EXCLUDED.quiet_hours_enabled, \
               quiet_start = EXCLUDED.quiet_start, \
               quiet_end = EXCLUDED.quiet_end, \
               timezone = EXCLUDED.timezone, \
               updated_at = now()",
    )
    .bind(tid)
    .bind(uid)
    .bind(merged.due_task)
    .bind(merged.new_lead)
    .bind(merged.deal)
    .bind(merged.message)
    .bind(merged.support_ticket)
    .bind(merged.info)
    .bind(merged.quiet_hours_enabled)
    .bind(&merged.quiet_start)
    .bind(&merged.quiet_end)
    .bind(&merged.timezone)
    .execute(&s.db)
    .await?;

    let saved = super::push::load_prefs(&s.db, tid, uid).await;
    Ok(Json(preferences_json(&saved)))
}

#[cfg(test)]
mod push_tests {
    use super::*;

    #[test]
    fn expo_token_shape_is_checked() {
        assert!(valid_expo_token(
            "ExponentPushToken[xxxxxxxxxxxxxxxxxxxxxx]"
        ));
        assert!(valid_expo_token("ExpoPushToken[abcdefghijklmnopqrstuv]"));
        assert!(!valid_expo_token("random-string"));
        assert!(!valid_expo_token("ExponentPushToken[has space xxxxxxx]"));
        assert!(!valid_expo_token("ExpoPushToken[x]"));
        assert!(!valid_expo_token("ExponentPushToken[short"));
    }

    #[test]
    fn hhmm_validation() {
        assert!(hhmm_ok("00:00"));
        assert!(hhmm_ok("23:59"));
        assert!(!hhmm_ok("24:00"));
        assert!(!hhmm_ok("7:00"));
        assert!(!hhmm_ok("22:60"));
        assert!(!hhmm_ok(""));
    }
}
