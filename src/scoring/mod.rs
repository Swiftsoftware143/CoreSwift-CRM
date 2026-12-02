pub mod engine;
pub mod handlers;
pub mod models;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/rules", axum::routing::get(handlers::list_rules))
        .route("/rules", axum::routing::post(handlers::create_rule))
        .route("/rules/:id", axum::routing::patch(handlers::update_rule))
        .route("/rules/:id", axum::routing::delete(handlers::delete_rule))
        .route(
            "/scores/:contact_id",
            axum::routing::get(handlers::get_score),
        )
        .route(
            "/calculate/:contact_id",
            axum::routing::post(handlers::calculate_score),
        )
        .route(
            "/history/:contact_id",
            axum::routing::get(handlers::get_score_history),
        )
        .route(
            "/distribution",
            axum::routing::get(handlers::score_distribution),
        )
        .route("/thresholds", axum::routing::get(handlers::list_thresholds))
        // The hot-lead bar (kanban t_97689541): what the scoring engine DOES at the top of the range.
        // The tasks it produces are the tasks module's (`src/tasks/`).
        .route(
            "/lead-tasks",
            axum::routing::get(handlers::get_lead_task_settings)
                .put(handlers::update_lead_task_settings),
        )
        .route(
            "/thresholds",
            axum::routing::post(handlers::create_threshold),
        )
        .route(
            "/thresholds/:id",
            axum::routing::delete(handlers::delete_threshold),
        )
        .route("/webhooks", axum::routing::get(handlers::list_webhooks))
        .route("/webhooks", axum::routing::post(handlers::create_webhook))
        .route(
            "/webhooks/:id",
            axum::routing::delete(handlers::delete_webhook),
        )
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
