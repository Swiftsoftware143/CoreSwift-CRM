//! The canonical event inbox — THREE doors, ONE event (kanban t_cf475ea4, spec C).
//!
//! * **snippet** — a public token + a tiny JS file a customer's site loads; it posts what happened.
//! * **native integration** — a provider-shaped payload (order paid, cart abandoned, message replied)
//!   mapped to the canonical vocabulary.
//! * **server-side API** — `POST /api/v1/sequence-events` with an issued key and an idempotency key.
//!
//! All three call [`handlers::apply_event`], which writes ONE row to `sequence_events`, resolves the
//! person, applies the mandatory stop (a purchase ends every active sequence for that person, with
//! `stop_reason = 'purchase'`) and then enrols the person into every ACTIVE sequence whose
//! `trigger_event` matches. A replayed server call with the same idempotency key writes nothing.

pub mod handlers;

use crate::AppState;
use axum::Router;

/// Console arms — the console wraps them in a session middleware.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/",
            axum::routing::get(handlers::recent).post(handlers::record_console),
        )
        .route("/doors", axum::routing::get(handlers::doors))
        .route("/test", axum::routing::post(handlers::test_door))
}

pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(axum::middleware::from_fn_with_state(
        state,
        crate::auth::middleware::auth_middleware,
    ))
}

/// The public arms: the snippet, its JS file and the native integration. No session and no key —
/// the workspace token in the query string names the workspace, and it can only WRITE an event.
pub fn public_router() -> Router<AppState> {
    use tower_http::cors::{Any, CorsLayer};
    Router::new()
        .route("/snippet", axum::routing::post(handlers::record_snippet))
        .route("/snippet.js", axum::routing::get(handlers::snippet_js))
        .route("/native", axum::routing::post(handlers::record_native))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
}
