//! HTTP arms for the "Money left on the table" report (kanban t_8b1f5c98) — one handler set, two
//! credential layers: the console (`/api/money-left`, a signed-in session) and the issued-key door
//! (`/api/v1/money-left`, a workspace key or a session). The account comes from the credential; no
//! arm takes a workspace id.

use axum::extract::{Extension, State};
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::service;

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn actor(c: &Claims) -> Option<Uuid> {
    Uuid::parse_str(&c.sub).ok()
}

/// `GET /api/money-left/report` — the four groups as the records stand. A pure read: it never
/// writes and never invents a figure.
pub async fn report(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::report(&s, t).await?))
}

#[derive(Debug, Deserialize)]
pub struct FollowUpBody {
    pub contact_id: Uuid,
    pub group: String,
}

/// `POST /api/money-left/follow-up` — "Create follow-up": writes ONE draft into the Approvals
/// queue for that person. Nothing is sent: the queue's own Approve is the one send door, and a
/// second press hands back the same draft.
pub async fn follow_up(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<FollowUpBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(
        service::create_follow_up(&s, t, req.contact_id, &req.group, actor(&c)).await?,
    ))
}
