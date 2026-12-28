pub mod actions;
pub mod defaults;
pub mod engine;
pub mod handlers;
pub mod models;
pub mod presets;
pub mod scan;
pub mod stop_rules;
pub mod wake;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/rules", axum::routing::get(handlers::list_rules))
        .route("/rules", axum::routing::post(handlers::create_rule))
        .route("/rules/:id", axum::routing::get(handlers::get_rule))
        .route("/rules/:id", axum::routing::patch(handlers::update_rule))
        .route("/rules/:id", axum::routing::delete(handlers::delete_rule))
        .route(
            "/presets",
            axum::routing::get(handlers::list_presets).post(handlers::save_own_preset),
        )
        .route(
            "/presets/:id",
            axum::routing::delete(handlers::delete_own_preset),
        )
        .route(
            "/presets/master/:key",
            axum::routing::patch(handlers::update_master_preset),
        )
        // Plan gating — the admin controls this module per plan
        // (the module & feature registry is the source of truth for the admin UI — see src/module_registry).
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            crate::features::FeatureGate::new(state.db.clone(), "automation", "Automations"),
            crate::features::gate_mw,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
