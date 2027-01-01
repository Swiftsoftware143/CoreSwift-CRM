//! MILESTONE PLAYBOOKS (audit gap 12.8, as changed by David on 2026-12-31: milestones, not birthdays).
//!
//! 13 ready-made automations that react to something real: a purchase, a reorder date, a stalled deal, a
//! closed ticket, a finished setup, a year together. `playbooks.json` is the approved wording; an
//! account installs a playbook as a draft and can change every word.
//!
//! ONE ENGINE. A playbook is an ordinary `automation_rules` row whose steps wait in `delayed_actions`,
//! so the pause switch, the stop ledger, the message cap, sending hours, unsubscribes and signatures
//! are the ones every other automation uses. What lives here is what those rows could not say: which
//! event starts them (`scan.rs` and the hooks), what ends them, and how a `[field]` is filled in.
//!
//! WHAT IS ON AND WHAT IS OFF. Everything here is visible and usable. Messages to contacts wait behind
//! `milestone_settings.sending_enabled` and closing dead deals behind `auto_close_enabled`; both ship
//! OFF. Tasks for the team work as soon as a playbook is turned on.

pub mod handlers;
pub mod public;
pub mod scan;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// Without a credential layer: the console and `/api/v1` each supply their own.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", routing::get(handlers::overview))
        .route("/settings", routing::put(handlers::save_settings))
        .route("/signals", routing::post(handlers::add_signals))
        .route("/closing-soon", routing::get(handlers::closing_soon))
        .route("/runs/:id/stop", routing::post(handlers::stop_run))
        .route("/:code/install", routing::post(handlers::install))
        .route("/:code", routing::put(handlers::edit))
        .route("/:code/turn-on", routing::post(handlers::turn_on))
        .route("/:code/turn-off", routing::post(handlers::turn_off))
}

pub fn router(state: AppState) -> Router<AppState> {
    routes()
        .layer(middleware::from_fn_with_state(
            crate::features::FeatureGate::new(state.db.clone(), "automation", "Automations"),
            crate::features::gate_mw,
        ))
        .layer(middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

/// The pages a customer opens from an email. The signed link is the credential, so they are named in
/// `auth::route_policy::PUBLIC_ROUTES`.
pub fn public_router() -> Router<AppState> {
    Router::new()
        .route(
            "/preferences/:token",
            routing::get(public::preferences_page).post(public::save_preferences),
        )
        .route(
            "/rate/:token",
            routing::get(public::rating_page).post(public::save_rating),
        )
        .route(
            "/keep/:token",
            routing::get(public::keep_page).post(public::save_keep),
        )
        .route("/go/:token", routing::get(public::review_redirect))
}
