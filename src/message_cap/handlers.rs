//! HTTP arms for the message cap (kanban t_3381e438) — one handler set, two credential layers:
//! the console (`/api/message-cap`, a signed-in session) and the issued-key door
//! (`/api/v1/message-cap`, a workspace key or a session). The account comes from the credential; no
//! arm takes a workspace id.

use axum::extract::{Extension, Path, Query, State};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::service::{self, Caps};

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn actor(c: &Claims) -> Option<Uuid> {
    Uuid::parse_str(&c.sub).ok()
}

/// `GET /api/message-cap/settings` — the account's four numbers, with the starting values beside them.
pub async fn get_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::settings_json(&s.db, t).await))
}

#[derive(Debug, Deserialize)]
pub struct SettingsBody {
    pub daily_max: i32,
    pub weekly_max: i32,
    pub sms_daily_max: i32,
    pub sms_weekly_max: i32,
}

/// `PUT /api/message-cap/settings` — save the four numbers. Refuses numbers that cannot work, in
/// words (e.g. a weekly cap below the daily one, or a text cap above the overall cap).
pub async fn put_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<SettingsBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let caps = Caps {
        daily_max: body.daily_max,
        weekly_max: body.weekly_max,
        sms_daily_max: body.sms_daily_max,
        sms_weekly_max: body.sms_weekly_max,
    };
    service::validate(&caps).map_err(AppError::Validation)?;
    service::save_caps(&s.db, t, &caps, actor(&c)).await?;
    Ok(Json(service::settings_json(&s.db, t).await))
}

#[derive(Debug, Deserialize)]
pub struct HeldQuery {
    pub status: Option<String>,
    pub contact_id: Option<Uuid>,
}

/// `GET /api/message-cap/held` — the waiting list (or one status of it), newest first, with the
/// person and the automation named.
pub async fn list_held(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HeldQuery>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let status = q
        .status
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_lowercase);
    if let Some(st) = status.as_deref() {
        if !["held", "sent", "skipped", "dropped", "failed"].contains(&st) {
            return Err(AppError::Validation(format!(
                "unknown status \"{}\" — use held, sent, skipped, dropped or failed",
                st
            )));
        }
    }
    let rows: Vec<(
        Uuid,
        Uuid,
        Option<String>,
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        chrono::DateTime<chrono::Utc>,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
        "SELECT h.id, h.contact_id, \
                NULLIF(trim(COALESCE(c.first_name, '') || ' ' || COALESCE(c.last_name, '')), ''), \
                c.email, h.channel, h.status, h.automation_name, h.automation_type, h.priority, \
                h.source, h.reason, h.held_at, h.expires_at \
           FROM message_cap_held h \
           JOIN contacts c ON c.id = h.contact_id AND c.tenant_id = h.tenant_id \
          WHERE h.tenant_id = $1 \
            AND ($2::text IS NULL OR h.status = $2) \
            AND ($3::uuid IS NULL OR h.contact_id = $3) \
          ORDER BY h.held_at DESC LIMIT 200",
    )
    .bind(t)
    .bind(status.as_deref())
    .bind(q.contact_id)
    .fetch_all(&s.db)
    .await?;
    let items: Vec<serde_json::Value> = rows
        .into_iter()
        .map(
            |(
                id,
                contact_id,
                name,
                email,
                channel,
                status,
                automation_name,
                automation_type,
                priority,
                source,
                reason,
                held_at,
                expires_at,
            )| {
                json!({
                    "id": id,
                    "contact_id": contact_id,
                    "contact_name": name,
                    "contact_email": email,
                    "channel": channel,
                    "status": status,
                    "automation_name": automation_name,
                    "automation_type": automation_type,
                    "source": source,
                    "priority": priority,
                    "reason": reason,
                    "held_at": held_at.to_rfc3339(),
                    "expires_at": expires_at.to_rfc3339(),
                })
            },
        )
        .collect();
    Ok(Json(json!({ "count": items.len(), "items": items })))
}

/// `GET /api/message-cap/contact/:id` — one person's usage and the message-cap notes on their
/// timeline (the same events the contact timeline endpoint returns, kind "note").
pub async fn contact_usage(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(t)
            .fetch_optional(&s.db)
            .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!(
            "contact {} not found",
            contact_id
        )));
    }
    let caps = service::caps_for(&s.db, t).await;
    let usage = service::usage_for(&s.db, t, contact_id).await?;
    let notes: Vec<(String, String, chrono::DateTime<chrono::Utc>, serde_json::Value)> =
        sqlx::query_as(
            "SELECT title, event_type, created_at, payload FROM events \
              WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2 \
                AND event_type IN ('message_cap_held', 'message_cap_dropped', 'message_cap_skipped') \
              ORDER BY created_at DESC LIMIT 20",
        )
        .bind(t)
        .bind(contact_id)
        .fetch_all(&s.db)
        .await?;
    Ok(Json(json!({
        "contact_id": contact_id,
        "caps": {
            "daily_max": caps.daily_max,
            "weekly_max": caps.weekly_max,
            "sms_daily_max": caps.sms_daily_max,
            "sms_weekly_max": caps.sms_weekly_max,
        },
        "usage": {
            "last_24h": usage.last_24h,
            "last_7d": usage.last_7d,
            "sms_24h": usage.sms_24h,
            "sms_7d": usage.sms_7d,
        },
        "notes": notes.into_iter().map(|(title, event_type, created_at, payload)| json!({
            "title": title,
            "event_type": event_type,
            "created_at": created_at.to_rfc3339(),
            "detail": payload.get("reason").and_then(|v| v.as_str()).unwrap_or(""),
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Debug, Deserialize)]
pub struct ReportBody {
    pub contact_id: Option<Uuid>,
    pub email: Option<String>,
    pub phone: Option<String>,
    /// Default "sms". Only "sms" and "email" are counted.
    pub channel: Option<String>,
    /// Who sent it — default "missedcallrespondr".
    pub source: Option<String>,
    /// When it went (RFC 3339). Absent = right now.
    pub sent_at: Option<String>,
    /// Free-form note kept on the row.
    pub detail: Option<serde_json::Value>,
}

/// `POST /api/message-cap/report` — MissedCall Respondr (or any fleet app sending a marketing text
/// for this account) reports the text it just sent so it counts toward the person's cap here.
pub async fn report(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<ReportBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let channel = body
        .channel
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("sms")
        .to_lowercase();
    if channel != "sms" && channel != "email" {
        return Err(AppError::Validation(
            "channel must be \"sms\" or \"email\"".to_string(),
        ));
    }
    let contact_id = resolve_contact(
        &s.db,
        t,
        body.contact_id,
        body.email.as_deref(),
        body.phone.as_deref(),
    )
    .await?;
    let sent_at = match body.sent_at.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(
            chrono::DateTime::parse_from_rfc3339(raw.trim())
                .map(|d| d.with_timezone(&chrono::Utc))
                .map_err(|_| {
                    AppError::Validation("sent_at must be an RFC 3339 date-time".to_string())
                })?,
        ),
        _ => None,
    };
    let source = body
        .source
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("missedcallrespondr")
        .to_lowercase();
    let detail = body.detail.unwrap_or_else(|| json!({}));
    let id =
        service::report_marketing_text(&s.db, t, contact_id, &channel, &source, sent_at, detail)
            .await?;
    let caps = service::caps_for(&s.db, t).await;
    let usage = service::usage_for(&s.db, t, contact_id).await?;
    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({
            "recorded": true,
            "id": id,
            "contact_id": contact_id,
            "channel": channel,
            "source": source,
            "usage": {
                "last_24h": usage.last_24h,
                "last_7d": usage.last_7d,
                "sms_24h": usage.sms_24h,
                "sms_7d": usage.sms_7d,
            },
            "caps": {
                "daily_max": caps.daily_max,
                "weekly_max": caps.weekly_max,
                "sms_daily_max": caps.sms_daily_max,
                "sms_weekly_max": caps.sms_weekly_max,
            },
        })),
    ))
}

async fn resolve_contact(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    contact_id: Option<Uuid>,
    email: Option<&str>,
    phone: Option<&str>,
) -> Result<Uuid, AppError> {
    if let Some(cid) = contact_id {
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM contacts WHERE id = $1 AND tenant_id = $2")
                .bind(cid)
                .bind(tenant_id)
                .fetch_optional(db)
                .await?;
        return found.ok_or_else(|| AppError::NotFound(format!("contact {cid} not found")));
    }
    if let Some(addr) = email.map(str::trim).filter(|v| !v.is_empty()) {
        let found: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) \
              ORDER BY updated_at DESC LIMIT 1",
        )
        .bind(tenant_id)
        .bind(addr)
        .fetch_optional(db)
        .await?;
        return found.ok_or_else(|| {
            AppError::Validation(format!(
                "no contact in this account has the email address {addr}"
            ))
        });
    }
    if let Some(raw) = phone.map(str::trim).filter(|v| !v.is_empty()) {
        let digits: String = raw.chars().filter(|ch| ch.is_ascii_digit()).collect();
        if digits.len() < 7 {
            return Err(AppError::Validation(
                "that phone number is too short to match a contact".to_string(),
            ));
        }
        let found: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM contacts \
              WHERE tenant_id = $1 \
                AND regexp_replace(COALESCE(phone, ''), '[^0-9]', '', 'g') <> '' \
                AND (regexp_replace(COALESCE(phone, ''), '[^0-9]', '', 'g') = $2 \
                     OR right(regexp_replace(COALESCE(phone, ''), '[^0-9]', '', 'g'), 10) = right($2, 10)) \
              ORDER BY updated_at DESC LIMIT 1",
        )
        .bind(tenant_id)
        .bind(&digits)
        .fetch_optional(db)
        .await?;
        return found.ok_or_else(|| {
            AppError::Validation(format!(
                "no contact in this account has the phone number {raw}"
            ))
        });
    }
    Err(AppError::Validation(
        "name the contact: send contact_id, email or phone".to_string(),
    ))
}
