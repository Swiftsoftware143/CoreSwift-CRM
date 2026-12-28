//! THE DAILY CALL LIST (kanban t_60fb3c21) — the "Call today" screen.
//!
//! Up to 25 people, ranked by the FIRST reason that fits (callback due, reply waiting, ready now,
//! quote viewed, invoice overdue, hot score); a "Call" link that opens the phone's dialer or
//! MissedCall Respondr when the account has it connected (CoreSwift never places a call), and the
//! five results a person can pick afterwards (Reached, Voice mail, No answer, Not interested, Call
//! back on a date) saved on the contact's own timeline.
//!
//! Two mounts, ONE handler set (the fleet's `/api/v1` pattern): [`routes`] carries no credential
//! layer and is nested under `/api/v1` (a workspace's issued key or a console session) and
//! [`router`] is the console's own `/api/call-list` mount.

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, Router};

/// The arms, WITHOUT a credential layer — mounted by the console router below and by the
/// `/api/v1` door, which admits a key or a session at one middleware.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/today", axum::routing::get(handlers::today))
        .route("/results", axum::routing::post(handlers::record_result))
        .route(
            "/contact/:id",
            axum::routing::get(handlers::contact_history),
        )
}

/// The console's mount: a signed-in session, the same `auth_middleware` every console screen uses.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}
