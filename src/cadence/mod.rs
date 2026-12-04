//! The behavioural cadence screen's own door (David, 2026-12-04).
//!
//! WHY THIS IS NOT UNDER `/api/automation`: that router carries the `automation` plan gate, and the
//! whole product point is that ordinary follow-up must not need a paid builder. Measured on live
//! 2026-12-04, `plan_modules.enabled` for `automation` is FALSE on the `free` plan — a new signup
//! would arrive with the cadence seeded (see `automation::defaults`) and could not SEE it, let alone
//! pause or retime it.
//!
//! So this module answers three questions and nothing else:
//!   GET   /api/cadence                what is running, how often it has run, and which steps spend
//!                                     AI credits (the answer is: none of them)
//!   PATCH /api/cadence/steps/:id      retime or pause ONE default step
//!   POST  /api/cadence/steps/restore  put back any default step the customer deleted
//!
//! It never creates arbitrary rules and never touches one the customer authored: every statement is
//! scoped to `trigger_config->>'default_cadence' = 'true'`, which only the seed writes.

pub mod handlers;
pub mod mcp;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", axum::routing::get(handlers::get_cadence))
        // Literal before param: axum matches in registration order.
        .route(
            "/steps/restore",
            axum::routing::post(handlers::restore_steps),
        )
        .route("/steps/:id", axum::routing::patch(handlers::update_step))
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
