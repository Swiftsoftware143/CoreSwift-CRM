//! HTTP arms for the win-back builder and report (kanban t_8b82d1c2, Card 9) — one handler set,
//! two credential layers: the console (`/api/win-back`, a signed-in session) and the issued-key
//! door (`/api/v1/win-back`, a workspace key or a session). The account comes from the credential;
//! no arm takes a workspace id.

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::service;

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// `GET /api/win-back/options` — win-back templates (step 4) and this account's live IncentiveSwift
/// campaigns (step 3). Nothing is written.
pub async fn options(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::options(&s.db, t).await?))
}

#[derive(Debug, Deserialize)]
pub struct PreviewQuery {
    pub audience: Option<String>,
    pub days: Option<String>,
    pub rule_id: Option<Uuid>,
}

/// `GET /api/win-back/preview?audience=&days=[&rule_id=]` — how many people match BEFORE saving.
pub async fn preview(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<PreviewQuery>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(
        service::preview(
            &s.db,
            t,
            q.audience.as_deref(),
            q.days.as_deref(),
            q.rule_id,
        )
        .await?,
    ))
}

/// `GET /api/win-back/rules` — this account's win-back automations (draft or on) with how many
/// people have entered each.
pub async fn list_rules(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::list_rules(&s.db, t).await?))
}

/// `POST /api/win-back/rules` — the four-step setup creates a NORMAL automation in DRAFT.
pub async fn create_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<service::CreateWinBackRequest>,
) -> ApiResult<impl IntoResponse> {
    let body = service::create(&s, &c, req).await?;
    Ok((StatusCode::CREATED, Json(body)))
}

/// `GET /api/win-back/rules/:id/report` — people entered, replied, booked, bought and revenue.
pub async fn report(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::report(&s, t, id).await?))
}

/// `POST /api/win-back/rules/:id/run` — run this win-back's scan NOW (the same matching + 180-day
/// ledger the worker uses). A draft is refused.
pub async fn run_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::run_rule(&s, t, id).await?))
}

#[derive(Debug, Deserialize)]
pub struct SetActiveBody {
    pub is_active: bool,
}

/// `PATCH /api/win-back/rules/:id` — turn this win-back on or pause it (a NORMAL automation
/// underneath). Pausing cancels every message still waiting.
pub async fn set_active(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<SetActiveBody>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let value: Value = service::set_active(&s, t, id, req.is_active).await?;
    Ok(Json(value))
}
