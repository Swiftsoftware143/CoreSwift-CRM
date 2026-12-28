//! Analytics module.
//!
//! Pipeline analytics, score distribution, tag usage, and client usage stats.

pub mod handlers;
pub mod sales;

use crate::AppState;
use axum::{middleware, Router};

/// The analytics arms, WITHOUT a credential layer — mounted by the console router below and by the
/// `/api/v1` door, which admits a key or a session at one middleware (kanban t_21b29b36).
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/pipelines", axum::routing::get(handlers::pipeline_stats))
        .route("/scores", axum::routing::get(handlers::score_distribution))
        .route("/tags", axum::routing::get(handlers::tag_usage))
        .route("/contacts", axum::routing::get(handlers::contact_stats))
        .route(
            "/automations",
            axum::routing::get(handlers::automation_performance),
        )
        .route("/attribution", axum::routing::get(handlers::attribution))
        // SALE TRACKING (kanban t_5595cd40): the revenue report in three views (by campaign, by
        // tracked link, by automation), one sale in full, and the editable credit window.
        .route("/sales", axum::routing::get(sales::sales_report))
        .route(
            "/sales/window",
            axum::routing::get(sales::get_window).patch(sales::set_window),
        )
        .route("/sales/deal/:id", axum::routing::get(sales::sale_detail))
}

/// Build the analytics router with auth middleware.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}
