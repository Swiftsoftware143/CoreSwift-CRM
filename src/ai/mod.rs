//! AI Intelligence Layer — the brain of the Flawless Follow-up system.
//!
//! This module transforms rigid "If-Not-Then" rules into adaptive,
//! context-aware decisions. Instead of firing the same email template
//! at every inactive user after 24 hours, the AI decides:
//!
//! - WHICH channel to use (email vs SMS vs hybrid)
//! - WHAT message to send (personalized to their behavior)
//! - WHEN to send (optimal delivery window)
//! - WHETHER to escalate to a human
//!
//! The AI reads from account_health signals, event_logs, checklist_progress,
//! and contact scoring to make these decisions at runtime.

pub mod actions;
pub mod engine;
pub mod handlers;
pub mod mcp;
pub mod models;
pub mod registry;
pub mod router;

use crate::AppState;
use axum::{middleware, Router};

/// Build the AI router with auth middleware.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/prioritize", axum::routing::post(handlers::prioritize))
        .route("/predict", axum::routing::post(handlers::predict))
        .route("/recommend", axum::routing::post(handlers::recommend))
        .route("/message", axum::routing::post(handlers::compose_message))
        .route("/channel", axum::routing::post(handlers::suggest_channel))
        .route("/timing", axum::routing::post(handlers::suggest_timing))
        .route("/risk", axum::routing::post(handlers::assess_churn_risk))
        // Email-aware assistant (kanban t_13b99a22): answers a question about THIS account's own
        // stored mail, and drafts a reply as text. It never sends anything.
        .route("/assistant", axum::routing::post(handlers::assistant))
        // ONE INSTRUCTION, SEVERAL ACTIONS (David 2026-12-13). Preview stores a checked plan and
        // changes nothing; apply runs that stored plan once. No step can send mail.
        .route("/actions/preview", axum::routing::post(actions::preview))
        .route("/actions/apply", axum::routing::post(actions::apply))
        // What the AI cost this account, and whether our credential paid. Beside the features that spend it.
        .route("/usage", axum::routing::get(handlers::usage))
        // THE PROVIDER REGISTRY SCREEN (kanban t_252d5e94). Settings -> AI: which providers exist,
        // which one this workspace chose, its model / base URL / key, and a Test that calls it.
        .route(
            "/providers",
            axum::routing::get(handlers::providers).post(handlers::save_provider),
        )
        .route("/test", axum::routing::post(handlers::test_provider))
        // Plan gating — the admin controls this module per plan
        // (the module & feature registry is the source of truth for the admin UI — see src/module_registry).
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            crate::features::FeatureGate::new(state.db.clone(), "ai_enabled", "AI scoring"),
            crate::features::gate_mw,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
