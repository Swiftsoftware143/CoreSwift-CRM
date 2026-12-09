//! The versioned playbook store (kanban t_cf475ea4, spec B).
//!
//! A playbook is a definition, not a campaign: `goal`, the audience rule, the node graph of steps
//! (`send` / `wait` / `condition` / `split_test` / `end` with delays, conditions and next links), the
//! MANDATORY stop conditions, variants and learnings. Every save appends an immutable version, so a
//! run can always be read against the bytes it used. A graph with a cycle is refused at save with a
//! sentence that names the loop.
//!
//! Routes (mounted on the console and on `/api/v1`):
//!   GET  /api/playbooks              list (summary + latest version number)
//!   GET  /api/playbooks/:id          the playbook and its current definition
//!   POST /api/playbooks              create, version 1
//!   POST /api/playbooks/:id/versions save a new immutable version

pub mod handlers;

use crate::AppState;
use axum::Router;

/// The credential-free arms; the console and `/api/v1` each supply their own credential middleware.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/",
            axum::routing::get(handlers::list).post(handlers::create),
        )
        .route("/:id", axum::routing::get(handlers::get))
        .route("/:id/versions", axum::routing::post(handlers::save_version))
}

pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(axum::middleware::from_fn_with_state(
        state,
        crate::auth::middleware::auth_middleware,
    ))
}
