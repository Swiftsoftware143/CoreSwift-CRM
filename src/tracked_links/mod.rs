pub mod handlers;
pub mod models;
pub mod rewrite;
pub mod token;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", axum::routing::get(handlers::list_tracked_links))
        .route("/", axum::routing::post(handlers::create_tracked_link))
        // The per-link editor: destination, label, and the "on click apply tag(s)" set.
        .route(
            "/:id",
            axum::routing::put(handlers::update_tracked_link).delete(handlers::delete_tracked_link),
        )
        // Plan gating — the admin controls this module per plan
        // (the module & feature registry is the source of truth for the admin UI — see src/module_registry).
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            crate::features::FeatureGate::new(state.db.clone(), "tracked_links", "Tracked links"),
            crate::features::gate_mw,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}

/// Public (no auth) redirect router — mounted at /track (legacy hand-shared links).
pub fn public_router() -> Router<AppState> {
    Router::new().route(
        "/:slug",
        axum::routing::get(handlers::redirect_tracked_link),
    )
}

/// Public (no auth) signed redirect router — mounted at /t (every link in a sent message).
pub fn signed_router() -> Router<AppState> {
    Router::new().route("/:token", axum::routing::get(handlers::redirect_signed))
}
