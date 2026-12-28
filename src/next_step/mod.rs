//! AI NEXT STEP on the contact record (kanban t_b1f2de71).
//!
//! A "Next step" box on the contact record: ONE suggestion, a short reason that points at real
//! records, and a drafted message, with three buttons — Approve and send, Edit, Dismiss. The drafted
//! message is an `agent_drafts` row and approval is that queue's own send door, so nothing sends
//! without a person pressing it, and the caps are the same operator-agent caps.
//!
//! Two mounts, ONE handler set: [`routes`] carries no credential layer and is nested under
//! `/api/v1` (issued key or console session) and under `/api/next-steps` behind the session
//! middleware (see `main.rs`).

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The arms, WITHOUT a credential layer — mounted by the console router below and by the `/api/v1`
/// door, which admits a key or a session at one middleware.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/contact/:contact_id", routing::get(handlers::box_read))
        .route(
            "/contact/:contact_id/generate",
            routing::post(handlers::generate),
        )
        .route("/:id/approve", routing::post(handlers::approve))
        .route("/:id/dismiss", routing::post(handlers::dismiss))
        .route("/:id", routing::patch(handlers::edit))
}

/// The console mount: a signed-in session, the same `auth_middleware` every console screen uses.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}
