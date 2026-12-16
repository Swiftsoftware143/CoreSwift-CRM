pub mod fanout;
pub mod handlers;
pub mod push;
pub mod title;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        // In-app notifications (existing)
        .route("/", axum::routing::get(handlers::list))
        .route("/:id/read", axum::routing::post(handlers::mark_read))
        .route("/read-all", axum::routing::post(handlers::mark_all_read))
        .route("/unread-count", axum::routing::get(handlers::unread_count))
        // Push devices (the phone that receives this user's pushes; kanban t_645cef1c)
        .route(
            "/devices",
            axum::routing::get(handlers::list_devices).post(handlers::register_device),
        )
        .route(
            "/devices",
            axum::routing::delete(handlers::unregister_device),
        )
        .route(
            "/devices/unregister",
            axum::routing::post(handlers::unregister_device),
        )
        // Per-user push preferences (type switches + quiet hours)
        .route(
            "/preferences",
            axum::routing::get(handlers::get_preferences).put(handlers::save_preferences),
        )
        // Notification Rules CRUD
        .route("/rules", axum::routing::get(handlers::list_rules))
        .route("/rules", axum::routing::post(handlers::create_rule))
        .route("/rules/:id", axum::routing::patch(handlers::update_rule))
        .route("/rules/:id", axum::routing::delete(handlers::delete_rule))
        // Notification Queue
        .route("/queue", axum::routing::get(handlers::list_queue))
        .route(
            "/queue",
            axum::routing::post(handlers::enqueue_notification),
        )
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
