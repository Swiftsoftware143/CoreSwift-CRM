//! IncentiveSwift campaigns inside CoreSwift automations (kanban t_e85434ec).
//!
//! The dropdown in a campaign's email/SMS step lists the workspace's OWN connected IncentiveSwift
//! account's active campaigns (campaign NAMES only). Picking one links the campaign name in the
//! message and opens its link box — the SAME tracked-link model every other link uses (tags,
//! automation, per-contact signed URL, clicks). The campaign ID is stored on the step link; the
//! current name + URL resolve at send time, and an ended campaign pauses the message instead of
//! mailing a dead link.

pub mod client;
pub mod handlers;
pub mod render;

use crate::AppState;
use axum::{middleware, routing, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/status", routing::get(handlers::status))
        .route("/refresh", routing::post(handlers::refresh))
        .route("/settings", routing::put(handlers::update_settings))
        .route("/connection", routing::delete(handlers::disconnect))
        .route(
            "/campaign-links",
            routing::post(handlers::pick_campaign_link),
        )
        .route(
            "/campaign-links/:link_id",
            routing::put(handlers::update_campaign_link),
        )
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
