pub mod handlers;
pub mod models;
pub mod rewrite;
pub mod system_tags;
pub mod token;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", axum::routing::get(handlers::list_tracked_links))
        .route("/", axum::routing::post(handlers::create_tracked_link))
        // The link-type catalogue the editor's picker reads (before /:id so the literal wins).
        .route(
            "/catalog",
            axum::routing::get(handlers::link_catalog).post(handlers::create_link_category),
        )
        // Edit a link type in the picker (the Link types settings card) — the tenant's own row.
        .route(
            "/catalog/:slug",
            axum::routing::patch(handlers::set_link_category),
        )
        // A contact record's link panel: links clicked, and why an automation was entered.
        .route(
            "/contact/:contact_id/activity",
            axum::routing::get(handlers::contact_link_activity),
        )
        // The people behind a link's click number.
        .route(
            "/:id/clicks",
            axum::routing::get(handlers::list_link_clicks),
        )
        // The per-link editor: destination, label, type, automation and the "on click apply tag(s)" set.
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
    Router::new()
        .route("/:token", axum::routing::get(handlers::redirect_signed))
        // Completion signal: clicked vs completed survey (kanban t_30de16b1).
        .route(
            "/:token/complete",
            axum::routing::get(handlers::redirect_signed_complete)
                .post(handlers::post_signed_complete),
        )
}
