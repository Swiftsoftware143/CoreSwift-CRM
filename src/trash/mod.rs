//! THE TRASH — routes and handlers (David 2026-12-31).
//!
//! A signed-in person's screen, never an API key's: the boundary refuses a key on `/api/**` console
//! routes, and this module adds its own check on top so a deleted record can never be brought back
//! by a machine credential even if a door is added later.

pub mod service;

use axum::{
    extract::{Path, State},
    middleware, routing, Extension, Json, Router,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn user_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.sub).map_err(|_| AppError::Unauthorized)
}

/// A machine credential is refused here regardless of the boundary: the Trash is a person's screen.
/// An issued key is recognisable by its `csk_` prefix — the audience claim does NOT tell them apart
/// (a session and a key both carry `coreswift-api`), which is exactly the mistake this replaced.
pub(crate) fn refuse_machine(headers: &axum::http::HeaderMap) -> Result<(), AppError> {
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(str::trim)
        .unwrap_or_default();
    if bearer.starts_with("csk_") {
        return Err(AppError::ForbiddenReason(
            "The Trash is a signed-in person's screen — an API key cannot list or restore deleted records."
                .to_string(),
        ));
    }
    Ok(())
}

/// `GET /api/trash` — what has been deleted in this workspace and can still be put back.
pub async fn list_trash(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    refuse_machine(&headers)?;
    if !crate::auth::middleware::is_account_admin(&c.role) {
        return Err(AppError::ForbiddenReason(
            "Only an account admin can open the Trash.".to_string(),
        ));
    }
    let tenant = tenant_of(&c)?;
    let entries = service::list(&s.db, tenant).await?;
    Ok(Json(json!({
        "records": entries,
        "count": entries.len(),
        "retention_days": service::RETENTION_DAYS,
    })))
}

/// `POST /api/trash/:id/restore` — put one back. Admin or the person who deleted it.
pub async fn restore_entry(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    headers: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    refuse_machine(&headers)?;
    let tenant = tenant_of(&c)?;
    let user = user_of(&c)?;
    let deleted_by: Option<Uuid> = sqlx::query_scalar(
        "SELECT deleted_by FROM deleted_records WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&s.db)
    .await?
    .flatten();
    if !crate::auth::middleware::is_account_admin(&c.role) && deleted_by != Some(user) {
        return Err(AppError::ForbiddenReason(
            "Only an account admin, or the person who deleted it, can restore this record."
                .to_string(),
        ));
    }
    let out = service::restore(&s.db, tenant, id, Some(user)).await?;
    crate::audit::logger::log_event(
        &s.db,
        tenant,
        Some(user),
        "trash.restored",
        &out["kind"].as_str().unwrap_or("record"),
        None,
        Some(out.clone()),
        None,
    )
    .await;
    Ok(Json(out))
}

/// The console mount: a signed-in session only.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", routing::get(list_trash))
        .route("/:id/restore", routing::post(restore_entry))
        .layer(middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}
