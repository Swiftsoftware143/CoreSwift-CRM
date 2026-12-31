pub mod actions;
pub mod calendar_link;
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
        // The calendar dropdown (kanban t_1064fdee, Card 19): this account's own calendars by name,
        // so every automation message step saves the calendar ID and never its web address.
        .route(
            "/calendar-options",
            axum::routing::get(handlers::calendar_options),
        )
        .route("/rules", axum::routing::get(handlers::list_rules))
        .route("/rules", axum::routing::post(handlers::create_rule))
        // Card 22 (kanban t_46b01067): move this account's old rules onto the automation canvas.
        .route(
            "/rules/import-to-canvas",
            axum::routing::post(handlers::import_rules_to_canvas),
        )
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
