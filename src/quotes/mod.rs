//! Quotes (kanban t_6adfc57b, Card 4) — products/services list, quote records with versions,
//! the branded customer page, statuses, triggers and the PDF.
//!
//! Two mounts share ONE handler set: [`routes`] carries no credential layer and is nested under
//! `/api/v1` (issued key or console session) and under `/api/quotes` behind the session middleware.
//! The customer door is [`public_router`] at `/api/public/quotes` plus the branded HTML page at
//! `/q/:code` (root level, no account needed — the long random code is the credential).

pub mod handlers;
pub mod pdf;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The console / issued-key arms, without a credential layer.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/",
            routing::get(handlers::list_quotes).post(handlers::create_quote),
        )
        .route(
            "/:id",
            routing::get(handlers::get_quote)
                .put(handlers::update_quote)
                .delete(handlers::delete_quote),
        )
        .route("/:id/send", routing::post(handlers::send_quote))
        .route("/:id/revise", routing::post(handlers::revise_quote))
        .route("/:id/pdf", routing::get(handlers::quote_pdf))
}

/// The console mount: a signed-in session.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}

/// The customer's anonymous arms (long random code; no account, no session).
pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/:code", routing::get(handlers::public_quote))
        .route("/:code/accept", routing::post(handlers::public_accept))
        .route("/:code/decline", routing::post(handlers::public_decline))
        .route("/:code/question", routing::post(handlers::public_question))
        .route("/:code/pdf", routing::get(handlers::public_pdf))
}
