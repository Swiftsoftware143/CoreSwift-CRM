//! WIN-BACK BUILDER AND REPORT (kanban t_8b82d1c2, Card 9).
//!
//! Reuses the existing win-back templates (`campaign_templates`), the `win-back` automation preset
//! and the `contact.inactive` clock trigger. The builder creates a NORMAL automation in DRAFT; the
//! server-side matching (quiet = no reply/click/booking/call/purchase — opens do not count; leaves
//! out do-not-contact people and anyone with an open deal, open ticket or upcoming booking) is ONE
//! statement shared by the preview count and the scan; a person enters the same win-back at most
//! once every 180 days; the report counts entered / replied / booked / bought / revenue, with
//! revenue from the same money the revenue report (Card 3) counts.
//!
//! Two mounts, ONE handler set: [`routes`] carries no credential layer and is nested under
//! `/api/v1` (issued key or console session) and under `/api/win-back` behind the session
//! middleware (see `main.rs`).

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The arms, WITHOUT a credential layer — mounted by the console router below and by the `/api/v1`
/// door, which admits a key or a session at one middleware.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/options", routing::get(handlers::options))
        .route("/preview", routing::get(handlers::preview))
        .route(
            "/rules",
            routing::get(handlers::list_rules).post(handlers::create_rule),
        )
        .route("/rules/:id", routing::patch(handlers::set_active))
        .route("/rules/:id/report", routing::get(handlers::report))
        .route("/rules/:id/run", routing::post(handlers::run_rule))
}

/// The console mount: a signed-in session, the same `auth_middleware` every console screen uses.
/// Deliberately NOT behind the `automation` plan gate: the builder screen is available to every
/// account (the rule it creates is a normal automation and follows the normal automation rules).
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}
