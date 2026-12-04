//! Feedback — idea / bug / complaint from any signed-in user (kanban B209, t_2b4e36f9).
//!
//! A "Submit Feedback" button in the console sends a message that is NEVER anonymous: the row
//! records the account (`tenant_id` from the session's `aid`), the person (`user_id` from the
//! session's `sub`), the app (a compile-time constant) and the screen the caller named. The read
//! half is platform-operator only (`require_platform_admin`), so it is a real queue the team reads,
//! not a write-and-drop.
//!
//! 2026-12-04 — the queue became WORKABLE. `PATCH /api/feedback/:id` moves one item between
//! `open`, `reviewed` and `resolved` (operator only, same guard as the read), because a queue whose
//! rows can only be looked at is a list nobody can finish.

use axum::{
    extract::{Path, State},
    routing, Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// The app's own name, captured on every row so a message can never be mis-attributed when the
/// team reads it in any one console.
const APP_NAME: &str = "CoreSwift";

/// The states a piece of feedback can be in. `open` is what a submission starts as; the operator
/// moves it to `reviewed` once they have read it, and `resolved` when there is nothing left to do
/// (or nothing to do at all). Anything else is refused by name, so a typo can never park a row in
/// a state no screen knows how to render.
const FEEDBACK_STATUSES: [&str; 3] = ["open", "reviewed", "resolved"];

#[derive(Deserialize)]
pub struct SubmitFeedback {
    pub kind: String,
    pub screen: String,
    pub message: String,
}

#[derive(Deserialize)]
pub struct UpdateFeedback {
    pub status: String,
}

fn clean_text(raw: &str, max: usize, label: &str) -> Result<String, AppError> {
    let t = raw.trim();
    if t.is_empty() {
        return Err(AppError::Validation(format!("{label} is required.")));
    }
    if t.chars().count() > max {
        return Err(AppError::Validation(format!(
            "{label} is too long ({max} characters maximum)."
        )));
    }
    Ok(t.to_string())
}

/// POST /api/feedback — capture an idea / bug / complaint with account, person, app and screen.
pub async fn submit_feedback(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<SubmitFeedback>,
) -> ApiResult<Json<serde_json::Value>> {
    let account_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
    let kind = clean_text(&req.kind, 20, "Type")?;
    let screen = clean_text(&req.screen, 120, "Screen")?;
    let message = clean_text(&req.message, 4000, "Message")?;

    let row = sqlx::query(
        "INSERT INTO feedback (tenant_id, user_id, app, screen, kind, message) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(account_id)
    .bind(user_id)
    .bind(APP_NAME)
    .bind(&screen)
    .bind(&kind)
    .bind(&message)
    .fetch_one(&state.db)
    .await
    .map_err(AppError::Database)?;

    let id: Uuid = row.get("id");
    Ok(Json(json!({ "ok": true, "id": id })))
}

/// GET /api/feedback — the team-side queue, platform operator only.
pub async fn list_feedback(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Json<serde_json::Value>> {
    // Fail closed for anyone who is not a platform operator: feedback is the customer talking to
    // US, so the reader is the operator, never a tenant browsing its own (or another's) messages.
    crate::auth::platform_admin::require_platform_admin(&state.db, &claims.sub).await?;

    let rows = sqlx::query(
        "SELECT f.id, f.tenant_id, f.app, f.screen, f.kind, f.message, f.status, \
                u.email AS email, u.name AS name, \
                to_char(f.created_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at \
           FROM feedback f \
           LEFT JOIN users u ON u.id = f.user_id \
          ORDER BY f.created_at DESC \
          LIMIT 200",
    )
    .fetch_all(&state.db)
    .await
    .map_err(AppError::Database)?;

    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<Uuid, _>("id"),
                "account_id": r.get::<Uuid, _>("tenant_id"),
                "email": r.get::<Option<String>, _>("email"),
                "name": r.get::<Option<String>, _>("name"),
                "app": r.get::<String, _>("app"),
                "screen": r.get::<String, _>("screen"),
                "kind": r.get::<String, _>("kind"),
                "message": r.get::<String, _>("message"),
                "status": r.get::<String, _>("status"),
                "created_at": r.get::<String, _>("created_at"),
            })
        })
        .collect();

    Ok(Json(json!({ "count": items.len(), "feedback": items })))
}

/// PATCH /api/feedback/:id — the operator moves one item along the queue.
///
/// WHY THIS EXISTS (2026-12-04): the read half shipped this morning and the operator's Feedback
/// screen could only *look*. Every row carried a `status` column nobody rendered and nobody could
/// change, so "has anyone dealt with this?" had no answer short of re-reading the mail. The queue
/// is worked from the console, so the console needs the verb: `reviewed` = read and understood,
/// `resolved` = nothing left to do, `open` = put it back. The row is the record; this changes its
/// state and nothing else.
pub async fn update_feedback(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateFeedback>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::platform_admin::require_platform_admin(&state.db, &claims.sub).await?;

    let status = req.status.trim().to_ascii_lowercase();
    if !FEEDBACK_STATUSES.contains(&status.as_str()) {
        return Err(AppError::Validation(format!(
            "status must be one of: {}",
            FEEDBACK_STATUSES.join(", ")
        )));
    }

    let row = sqlx::query("UPDATE feedback SET status = $1 WHERE id = $2 RETURNING id, status")
        .bind(&status)
        .bind(id)
        .fetch_optional(&state.db)
        .await
        .map_err(AppError::Database)?;

    let Some(row) = row else {
        return Err(AppError::NotFound("no feedback with that id".into()));
    };

    Ok(Json(json!({
        "ok": true,
        "id": row.get::<Uuid, _>("id"),
        "status": row.get::<String, _>("status"),
    })))
}

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", routing::post(submit_feedback).get(list_feedback))
        .route("/:id", routing::patch(update_feedback))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
