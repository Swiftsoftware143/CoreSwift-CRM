//! HTTP arms for the contact "Next step" box (kanban t_b1f2de71) — one handler set, two credential
//! layers: the console (`/api/next-steps`, a signed-in session) and the issued-key door
//! (`/api/v1/next-steps`, a workspace key or a session). The account comes from the credential; no
//! arm takes a workspace id.

use axum::extract::{Extension, Path, State};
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

/// `GET /api/next-steps/contact/:contact_id` — the box as it stands, saved suggestion and all.
/// Pure read: never generates and never calls a model.
pub async fn box_read(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::box_state(&s, t, contact_id, false).await?))
}

/// `POST /api/next-steps/contact/:contact_id/generate` — what the box calls when it opens: hands
/// back the saved suggestion while the contact has no new activity (no AI call), otherwise makes
/// ONE and saves it as a draft in the approval queue. Nothing is sent.
pub async fn generate(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::generate(&s, t, contact_id, actor(&c)).await?))
}

/// `POST /api/next-steps/:id/approve` — Approve and send. Ends in the SAME send door the approval
/// queue uses.
pub async fn approve(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::approve(&s, t, id, actor(&c)).await?))
}

#[derive(Debug, Deserialize)]
pub struct DismissBody {
    pub reason: Option<String>,
}

/// `POST /api/next-steps/:id/dismiss` — hide the suggestion until the contact has new activity.
pub async fn dismiss(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    body: Option<Json<DismissBody>>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let reason = body.and_then(|Json(b)| b.reason);
    Ok(Json(service::dismiss(&s, t, id, reason.as_deref()).await?))
}

#[derive(Debug, Deserialize)]
pub struct EditBody {
    pub subject: Option<String>,
    pub body: Option<String>,
}

/// `PATCH /api/next-steps/:id` — Edit the drafted message (before anybody approves it).
pub async fn edit(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<EditBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(
        service::edit(&s, t, id, req.subject.as_deref(), req.body.as_deref()).await?,
    ))
}
