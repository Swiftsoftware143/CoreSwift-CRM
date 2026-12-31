//! THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69, Card 18; spec
//! /opt/swift/designs/coreswift-template-library.html).
//!
//! 80 playbooks, 9 categories, 16 packs — the PRODUCT a customer browses and installs as drafts.
//! The shared catalogue is owned by the SwiftSoftware admin (`library_playbooks`, `library_packs`,
//! `library_categories`, seeded from `catalog.rs`); installing copies ONE playbook into the
//! account's own records and never edits the shared definition.
//!
//! Doors: the console (`/api/playbook-library`, session), `/api/v1/playbook-library` (issued key
//! or session — the same handlers) and the MCP tools `coreswift_library_*`.
//!
//! The three protections are code, not copy (`filter.rs`), and the campaign runner calls the
//! outbound guard (`guard.rs`) before every library step leaves.

pub mod catalog;
pub mod conditions;
pub mod filter;
pub mod guard;
pub mod handlers;
pub mod milestone;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The credential-free arms; the console and `/api/v1` each supply their own credential layer.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/catalog", routing::get(handlers::catalog))
        .route(
            "/answers",
            routing::get(handlers::get_answers).put(handlers::put_answers),
        )
        .route("/packs", routing::get(handlers::packs))
        .route("/packs/:code", routing::get(handlers::pack_detail))
        .route(
            "/packs/:code/install",
            routing::post(handlers::install_pack),
        )
        .route("/playbooks/:code", routing::get(handlers::playbook_detail))
        .route(
            "/playbooks/:code/install",
            routing::post(handlers::install_playbook),
        )
        .route("/playbooks/:code/turn-on", routing::post(handlers::turn_on))
        .route(
            "/playbooks/:code/turn-off",
            routing::post(handlers::turn_off),
        )
        .route(
            "/playbooks/:code/confirm-check",
            routing::post(handlers::confirm_check),
        )
        .route("/playbooks/:code/tier", routing::put(handlers::set_tier))
        .route("/updates", routing::get(handlers::updates))
        .route(
            "/sending",
            routing::get(handlers::get_sending).put(handlers::put_sending),
        )
        .route(
            "/updates/:code/accept",
            routing::post(handlers::accept_update),
        )
        .route("/report", routing::get(handlers::report))
        .route("/gates", routing::get(handlers::gates))
        .route(
            "/gates/:gate/confirm",
            routing::post(handlers::confirm_gate),
        )
        .route("/accounts", routing::get(handlers::accounts))
}

/// The console mount: a signed-in session.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state,
        crate::auth::middleware::auth_middleware,
    ))
}
