//! "MARK JOB DONE" (kanban t_7b2f3629) — the button on a deal and on a booking that starts the
//! JobDone automation trigger (review request, its reminder, and the referral request).
//!
//! Two mounts, ONE handler set: [`routes`] carries no credential layer and is nested under
//! `/api/v1` (issued key or console session); [`router`] is the console's `/api/job-done` mount.

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", routing::post(handlers::mark))
        .route("/state/:kind/:id", routing::get(handlers::state))
}

pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}
