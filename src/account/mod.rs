pub mod branding;
pub mod export;
pub mod handlers;
pub mod models;
pub mod settings;

use crate::AppState;
pub mod setup;

use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/", axum::routing::get(handlers::list))
        .route("/", axum::routing::post(handlers::create))
        // Registered BEFORE `/:id`: axum matches in order, so "/setup" would otherwise be read as
        // an account id and answer a parse error instead of the setup state.
        .route("/setup", axum::routing::get(setup::account_setup))
        .route("/:id", axum::routing::get(handlers::get))
        .route("/:id", axum::routing::patch(handlers::update))
        .route("/:id", axum::routing::delete(handlers::delete))
        .route("/:id/settings", axum::routing::get(handlers::get_settings))
        .route(
            "/:id/settings",
            axum::routing::patch(handlers::update_settings),
        )
        // THE ONE BRANDING RECORD (David, 2026-11-30): one screen, one store. The id comes from the
        // JWT claim, never from the path, so a workspace cannot write another's brand.
        .route(
            "/branding",
            axum::routing::get(branding::get_branding).put(branding::save_branding),
        )
        // Per-tenant logo. These are the ONLY writers of `tenants.logo_url`, and the bytes live in
        // `tenant_logos`, served by the PUBLIC GET /api/branding/logo/:id a mail client fetches.
        .route(
            "/branding/logo",
            axum::routing::post(branding::upload_logo).delete(branding::delete_logo),
        )
        // The email this workspace's branding actually produces, RENDERED and returned — not sent
        // (kanban t_c5bec49c). The console's Preview card reads this instead of drawing its own
        // copy of the renderer, so what an operator sees cannot disagree with what is mailed.
        .route(
            "/branding/preview-body",
            axum::routing::get(branding::preview_body),
        )
        // Mail the CALLER that same rendered message, to their own address (kanban t_90845bc1):
        // the pane proves what the mailer BUILDS, an inbox proves what the customer's client
        // RENDERS. No body, no recipient field — the address comes from the signed-in row only.
        .route(
            "/branding/preview",
            axum::routing::post(branding::preview_email),
        )
        // The customer's OWN copy of the workspace, one JSON document (kanban t_e2ec5452). Parity
        // with the rest of the fleet, which all answer `/api/v1/account/export`; this is the
        // app-native twin at `/api/account/export`, behind this router's auth layer. The account
        // comes from the token, so there is no id to spoof.
        .route("/export", axum::routing::get(export::export_account))
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
