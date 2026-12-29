//! MESSAGE CAP (kanban t_3381e438) — the setting, the count, the wait, the drop.
//!
//! Every automated message an account sends to ONE person is counted per contact across all
//! channels (2 in any 24 hours, 5 in any 7 days by default; at most 1 marketing text a day and 3 a
//! week inside that total). Service messages and messages a person writes by hand never count and
//! are never held. A message over the cap waits in `message_cap_held`, is sent when there is room
//! (priority first, then oldest first, after re-checking stop rules and consent), is skipped and
//! logged after 7 days, and is dropped the moment the contact replies or asks to stop.
//!
//! Two mounts, ONE handler set: [`routes`] carries no credential layer and is nested under `/api/v1`
//! (issued key or console session) and under `/api/message-cap` behind the session middleware.

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The arms, WITHOUT a credential layer — mounted by the console router below and by the `/api/v1`
/// door, which admits a key or a session at one middleware.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/settings",
            routing::get(handlers::get_settings).put(handlers::put_settings),
        )
        .route("/held", routing::get(handlers::list_held))
        .route("/report", routing::post(handlers::report))
        .route("/contact/:id", routing::get(handlers::contact_usage))
}

/// The console mount: a signed-in session, the same `auth_middleware` every console screen uses.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}
