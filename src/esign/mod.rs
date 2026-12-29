//! E-signatures (kanban t_f606caf8, Card 5) — "Require signature" on a quote, signing for an
//! uploaded PDF, the signing record, the finished PDF and its expiring link.
//!
//! Two mounts share ONE handler set: [`routes`] carries no credential layer and is nested under
//! `/api/v1/esign` (issued key or console session) and under `/api/esign` behind the session
//! middleware. The signer's door is [`public_router`] at `/api/public/esign` plus the branded HTML
//! page at `/sign/:code` (root level, no account needed — the long random code is the credential).

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The console / issued-key arms, without a credential layer.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/",
            routing::get(handlers::list_documents).post(handlers::create_document),
        )
        .route("/from-quote", routing::post(handlers::create_from_quote))
        .route(
            "/:id",
            routing::get(handlers::get_document)
                .put(handlers::update_document)
                .delete(handlers::delete_document),
        )
        .route("/:id/send", routing::post(handlers::send_document))
        .route("/:id/void", routing::post(handlers::void_document))
        .route("/:id/pdf", routing::get(handlers::document_pdf))
        .route("/:id/download-link", routing::get(handlers::download_link))
        .route(
            "/:id/verify",
            routing::get(handlers::verify_document).post(handlers::verify_upload),
        )
}

/// The console mount: a signed-in session.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state,
        crate::auth::middleware::auth_middleware,
    ))
}

/// The signer's anonymous arms (long random code; no account, no session).
pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/:code", routing::get(handlers::public_info))
        .route("/:code/sign", routing::post(handlers::public_sign))
        .route("/:code/decline", routing::post(handlers::public_decline))
        .route("/:code/pdf", routing::get(handlers::public_pdf))
}
