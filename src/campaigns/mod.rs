//! Email Campaigns Module
//!
//! Groups multiple message templates into sequenced campaigns
//! with timed delays and tag-based triggers.
//!
//! Access: Tenant-scoped (all authenticated users)

pub mod branch;
pub mod enrol;
pub mod handlers;
pub mod models;
pub mod render;
pub mod runner;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", axum::routing::get(handlers::list))
        .route("/", axum::routing::post(handlers::create))
        .route("/:id", axum::routing::get(handlers::get))
        .route("/:id", axum::routing::patch(handlers::update))
        .route("/:id", axum::routing::delete(handlers::delete))
        .route("/:id/activate", axum::routing::post(handlers::activate))
        .route("/:id/pause", axum::routing::post(handlers::pause))
        // Steps
        .route("/steps", axum::routing::post(handlers::add_step))
        .route(
            "/steps/:step_id",
            axum::routing::patch(handlers::update_step),
        )
        .route(
            "/steps/:step_id",
            axum::routing::delete(handlers::delete_step),
        )
        // Triggers (tag -> campaign)
        .route("/:id/triggers", axum::routing::get(handlers::list_triggers))
        .route("/:id/triggers", axum::routing::post(handlers::add_trigger))
        .route(
            "/triggers/:trigger_id",
            axum::routing::delete(handlers::remove_trigger),
        )
        // Enrollments
        .route(
            "/:id/enrollments",
            axum::routing::get(handlers::list_enrollments),
        )
        // Flawless Follow-Up: branch the sequence on what the person actually did
        .route("/:id/followup", axum::routing::get(handlers::followup))
        .route(
            "/:id/followup/branches",
            axum::routing::put(handlers::save_branches),
        )
        .route(
            "/:id/followup/branches/:step_order",
            axum::routing::delete(handlers::clear_branches),
        )
        .route(
            "/:id/followup/run-now",
            axum::routing::post(handlers::run_now),
        )
        // An open / click / reply / silence can itself start a campaign
        .route(
            "/:id/engagement-triggers",
            axum::routing::get(handlers::list_engagement_triggers)
                .post(handlers::add_engagement_trigger),
        )
        .route(
            "/engagement-triggers/:trigger_id",
            axum::routing::delete(handlers::remove_engagement_trigger),
        )
        .route("/:id/enroll", axum::routing::post(handlers::enroll_contact))
        .route(
            "/enrollments/:enrollment_id",
            axum::routing::patch(handlers::update_enrollment),
        )
        // Action: build full campaign from template names
        .route("/build", axum::routing::post(handlers::build_campaign))
        // A won deal asks for a review (kanban t_a43781bc): build the sequence in one call, and
        // preview exactly what the runner will send.
        .route(
            "/review-request",
            axum::routing::post(handlers::review_request),
        )
        .route("/:id/preview", axum::routing::get(handlers::preview))
        // Sync a tag from FunnelSwift to CRM Swift
        .route(
            "/sync-tag",
            axum::routing::post(handlers::sync_funnelswift_tag),
        )
        // Plan gating — the admin controls this module per plan
        // (the module & feature registry is the source of truth for the admin UI — see src/module_registry).
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            crate::features::FeatureGate::new(state.db.clone(), "campaigns", "Campaigns"),
            crate::features::gate_mw,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
