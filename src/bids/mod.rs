//! GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17).
//!
//! One record per bid opportunity — agency, solicitation number, link, bidding business, the
//! questions deadline, the due date AND TIME with its time zone, status, notes, tracked files and
//! the agency contact. The owner's own reminder tasks (14, 7 and 2 days before the due date and
//! 2 days before the questions deadline, editable) live in the normal task list.
//!
//! A contact connected to a bid is NEVER messaged automatically: [`service::messaging_block`] is
//! consulted by every automated send door.

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The console / issued-key arms without a credential layer. Mounted under `/api/bids` (session)
/// and `/api/v1/bids` (issued key or session).
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/",
            routing::get(handlers::list_bids).post(handlers::create_bid),
        )
        .route(
            "/settings",
            routing::get(handlers::get_settings).put(handlers::put_settings),
        )
        .route(
            "/:id",
            routing::get(handlers::get_bid).patch(handlers::patch_bid),
        )
}

/// The console mount: a signed-in session.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state,
        crate::auth::middleware::auth_middleware,
    ))
}
