//! INDUSTRY PACKS (kanban t_57952d51) — "What kind of business is this?" at signup and in settings,
//! and a one-click starting kit for that trade: ONE pipeline with its own stages, tags, a service
//! list WITHOUT prices, draft emails and DRAFT automations.
//!
//! Two mounts, ONE handler set: [`routes`] carries no credential layer and is nested under
//! `/api/v1` (issued key or console session) and under `/api/industry-packs` behind the session
//! middleware; [`public_router`] carries the anonymous catalogue `/catalog` the signup form reads.
//!
//! Loading is idempotent (unique load row per workspace + pack), never overwrites existing records
//! (a name collision adds the pack name to the NEW item), records the pack VERSION so a later pack
//! edit never reaches an account that already loaded it, and sends nothing (automations are saved
//! `is_active = false`, emails `status = 'draft'`).

pub mod handlers;
pub mod packs;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The signed-in arms, WITHOUT a credential layer — mounted by the console router below and by the
/// `/api/v1` door, which admits a key or a session at one middleware.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", routing::get(handlers::list))
        .route("/:code/preview", routing::get(handlers::preview))
        .route("/:code/load", routing::post(handlers::load))
}

/// The console mount: a signed-in session, the same `auth_middleware` every console screen uses.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}

/// The anonymous catalogue (`GET /api/industry-packs/catalog`): the signup form reads it before an
/// account exists, and it carries no customer data.
pub fn public_router() -> Router<AppState> {
    Router::new().route("/catalog", routing::get(handlers::catalog))
}
