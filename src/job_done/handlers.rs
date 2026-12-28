//! HTTP arms for "Mark job done" (kanban t_7b2f3629).

use axum::extract::{Extension, State};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::service;

#[derive(Debug, Deserialize)]
pub struct MarkBody {
    /// `deal` or `booking`.
    pub kind: String,
    pub id: Uuid,
}

/// `POST /api/job-done` (and `/api/v1/job-done`) — mark a deal or a booking done. Pressing it a
/// second time changes nothing and starts nothing: the response says `already_done: true`.
pub async fn mark(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<MarkBody>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let actor = Uuid::parse_str(&c.sub).ok();
    let kind = b.kind.trim().to_lowercase();
    let m = service::mark(&s.db, t, actor, &kind, b.id).await?;
    if !m.already_done {
        crate::audit::logger::log_event(
            &s.db,
            t,
            actor,
            "job_done.mark",
            &kind,
            Some(b.id),
            Some(json!({
                "contact_id": m.contact_id,
                "automations_started": m.automations_started,
            })),
            None,
        )
        .await;
    }
    Ok(Json(service::marked_json(&kind, b.id, &m)))
}

/// `GET /api/job-done/state/:kind/:id` — has this deal/booking been marked? (the button reads it)
pub async fn state(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    axum::extract::Path((kind, id)): axum::extract::Path<(String, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let kind = kind.trim().to_lowercase();
    let at: Option<chrono::DateTime<chrono::Utc>> = match kind.as_str() {
        "deal" => sqlx::query_scalar(
            "SELECT job_done_at FROM opportunities WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(t)
        .fetch_optional(&s.db)
        .await?
        .flatten(),
        "booking" => sqlx::query_scalar(
            "SELECT job_done_at FROM booking_orders WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(t)
        .fetch_optional(&s.db)
        .await?
        .flatten(),
        other => {
            return Err(AppError::Validation(format!(
                "kind must be 'deal' or 'booking', not '{other}'"
            )))
        }
    };
    Ok(Json(
        json!({ "kind": kind, "id": id, "job_done": at.is_some(), "job_done_at": at }),
    ))
}
