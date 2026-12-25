//! Agency module — the SwiftImpact Solutions agency roster INSIDE its own CoreSwift account
//! (Muse bus 9566/9567/9571/9572/9574; kanban t_000d7e38).
//!
//! The Agency tab is a private, tenant-scoped screen for the ONE workspace whose
//! `tenants.is_agency = true` (SwiftImpact Solutions). It lists and saves the agency's own
//! clients, mapping each client onto the ordinary CoreSwift records inside that workspace:
//!
//!   business / website / phone / email  -> companies row (find-or-create, no duplicate)
//!   contact                              -> contacts row linked to that company (find-or-create)
//!   access_email                         -> its OWN column + the address a `client_analytics`
//!                                           login is minted at (never the contact's email)
//!
//! It is deliberately SEPARATE from the portfolio module (`src/portfolio`: portfolio companies
//! and portfolio sync — the owner's own companies pushed to sibling apps). Nothing here reads
//! or writes `portfolio_companies`, and no `/api/admin/*` route lists these clients: the only
//! way a SwiftSoftware operator sees the roster is by impersonating the SwiftImpact account.
//!
//! Every arm answers 403 for any workspace with `is_agency = false`, enforced here by
//! [`handlers::require_agency`] — the SPA hides the nav entry for the same reason, never
//! instead of it.

pub mod handlers;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/clients",
            axum::routing::get(handlers::list).post(handlers::create),
        )
        .route(
            "/clients/:id",
            axum::routing::put(handlers::update).delete(handlers::archive),
        )
        .route(
            "/clients/:id/access",
            axum::routing::post(handlers::mint_access),
        )
        .route(
            "/client/analytics",
            axum::routing::get(handlers::client_analytics),
        )
        .layer(middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
