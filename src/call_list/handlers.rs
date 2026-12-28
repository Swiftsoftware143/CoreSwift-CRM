//! HTTP arms for the daily call list (kanban t_60fb3c21).

use axum::extract::{Extension, Path, State};
use axum::response::IntoResponse;
use axum::Json;
use uuid::Uuid;

use super::service::{self, RecordBody};
use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// `GET /api/call-list/today` (and `/api/v1/call-list/today`) — the list for today in the account's
/// time zone, up to 25 people, one row per person at their top reason.
pub async fn today(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tid = tenant(&c)?;
    Ok(Json(service::build(&s.db, tid).await?))
}

/// `POST /api/call-list/results` — save the result the person picked after a call.
pub async fn record_result(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<RecordBody>,
) -> ApiResult<impl IntoResponse> {
    let tid = tenant(&c)?;
    let user = Uuid::parse_str(&c.sub).ok();
    Ok(Json(service::record(&s.db, tid, user, body).await?))
}

/// `GET /api/call-list/contact/:id` — one contact's call history (the contact card's block).
pub async fn contact_history(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tid = tenant(&c)?;
    Ok(Json(service::history(&s.db, tid, id).await?))
}
