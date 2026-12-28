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
use std::sync::OnceLock;
use std::time::Duration;

/// The campaign runner's wake signal (kanban t_f5c0295c).
///
/// A tag assignment enrols the contact INSIDE the request, but the runner used to sleep a flat
/// 60 seconds between ticks, so the first step of a tag-triggered sequence could land a minute
/// after the operator tagged the person — the whole point of "tag them at the event and the email
/// goes while they are still standing there" was being lost to a poll interval.
///
/// The runner now waits on this signal with the 60-second tick as the ceiling: an enrolment calls
/// [`wake_runner`] and the next tick runs within milliseconds. The tick is NOT removed — time-based
/// steps, schedules and bookings still depend on it.
///
/// Process-wide on purpose: `enrol_for_tag` is called from many sites (the tag fan-out, the
/// automation actions, scoring, the events dispatcher) that hold only a pool, and there is exactly
/// one runner per process. Extra wakes are harmless: `run_due` claims its rows, so a wake and a
/// tick cannot send twice.
fn wake_signal() -> &'static tokio::sync::Notify {
    static WAKE: OnceLock<tokio::sync::Notify> = OnceLock::new();
    WAKE.get_or_init(tokio::sync::Notify::new)
}

/// Ask the campaign runner to look for due work now. Called after a successful enrolment.
pub fn wake_runner() {
    wake_signal().notify_one();
}

/// Sleep until an enrolment wakes us, or until the tick expires — whichever is first.
pub async fn wait_for_wake(tick: Duration) {
    let _ = tokio::time::timeout(tick, wake_signal().notified()).await;
}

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
        // IncentiveSwift campaigns picked into a step (kanban t_e85434ec): list + pick, then edit
        // the picked link's words/tag/automation and remove it.
        .route(
            "/steps/:step_id/campaign-links",
            axum::routing::get(handlers::list_step_campaign_links)
                .post(handlers::add_step_campaign_link),
        )
        .route(
            "/campaign-links/:link_id",
            axum::routing::patch(handlers::update_step_campaign_link)
                .put(handlers::update_step_campaign_link)
                .delete(handlers::delete_step_campaign_link),
        )
        .route(
            "/steps/:step_id",
            axum::routing::patch(handlers::update_step),
        )
        // Edit one step of a named campaign — the shape callers expected (Giraudy CEO report,
        // 2026-12-27: this path answered 404). PUT is the same write as PATCH.
        .route(
            "/:id/steps/:step_id",
            axum::routing::patch(handlers::update_campaign_step)
                .put(handlers::update_campaign_step),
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
