//! HTTP arms for industry packs (kanban t_57952d51).
//!
//! Console (`/api/industry-packs`, a signed-in session) and the issued-key door
//! (`/api/v1/industry-packs`, a workspace key or session) share [`super::routes`] — one handler set,
//! two credential layers. The catalogue (`/api/industry-packs/catalog`) is anonymous on purpose: the
//! signup page reads it to offer "What kind of business is this?" before any account exists, and it
//! carries no customer data. Every other arm takes the account from the credential.

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use uuid::Uuid;

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

use super::service;

fn tenant(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

/// `GET /api/industry-packs/catalog` — the packs this app carries (anonymous, no tenant data).
pub async fn catalog(State(_s): State<AppState>) -> impl IntoResponse {
    Json(service::catalog_json())
}

/// `GET /api/industry-packs` — the catalogue plus what this account already loaded.
pub async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::list(&s.db, t).await?))
}

/// `GET /api/industry-packs/:code/preview` — exactly what loading this pack will add.
pub async fn preview(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    Ok(Json(service::preview(&s.db, t, &code).await?))
}

/// `POST /api/industry-packs/:code/load` — load the pack once (DRAFT automations, DRAFT emails,
/// no overwrites). A second call answers `already_loaded: true` and adds nothing.
pub async fn load(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(code): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let t = tenant(&c)?;
    let user = Uuid::parse_str(&c.sub).ok();
    let out = service::load(&s.db, t, &code, user, "api").await?;
    let created = out.get("loaded").and_then(|v| v.as_bool()).unwrap_or(false);
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(out)))
}
