//! REFERRALS (kanban t_7b2f3629) — a personal referral link per customer, the new contact tied to
//! the person who sent them, and the ONE reward (the IncentiveSwift campaign the workspace picked)
//! the referrer earns when that person books or buys.
//!
//! Two mounts, ONE handler set (the fleet's `/api/v1` pattern): [`routes`] carries no credential
//! layer and is nested under `/api/v1` (a workspace's issued key or a console session) and
//! [`router`] is the console's own `/api/referrals` mount. The public arms are anonymous: the code
//! in the personal link is the credential (`/r/:code` page + `/api/public/referral/:code`).

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The arms, WITHOUT a credential layer — mounted by the console router below and by the
/// `/api/v1` door, which admits a key or a session at one middleware.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", routing::get(handlers::list))
        .route(
            "/settings",
            routing::get(handlers::get_settings).put(handlers::put_settings),
        )
        .route("/link", routing::post(handlers::create_link))
        .route("/link/:contact_id", routing::get(handlers::contact_link))
        .route("/automation", routing::post(handlers::automation))
}

/// The console's mount: a signed-in session, the same `auth_middleware` every console screen uses.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}
