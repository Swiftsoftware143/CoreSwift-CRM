//! Tasks module — the workspace task list, and the hot-lead bar that fills it (kanban t_97689541).
//!
//! The scoring engine already ranked contacts; the top of that range did nothing. A workspace's
//! `lead_tasks` setting names a score bar (default 70 — the engine's own hot floor), and when an
//! event carries a contact ACROSS it the engine writes one follow-up task, linked to the contact
//! and stamped with the score that raised it (`src/tasks/writer.rs`). The list is the screen those
//! tasks land on, and the same list takes a task a person adds by hand.
//!
//! Routes (all authenticated, all scoped to the caller's own workspace):
//!   GET    /api/tasks                    list + counts (status, contact_id, limit, offset)
//!   POST   /api/tasks                    add a task by hand
//!   GET    /api/tasks/:id                one task
//!   PATCH  /api/tasks/:id                change title/notes/due/priority/contact/deal/assignee
//!   POST   /api/tasks/:id/complete       mark done (stamps completed_at in the same statement)
//!   POST   /api/tasks/:id/reopen         clear the stamp with the status
//!   DELETE /api/tasks/:id                remove it
//!
//! The bar itself is read and changed through the scoring module
//! (`GET|PUT /api/scoring/lead-tasks`), because that is the screen an operator is on when they ask
//! "what happens when a lead goes hot".

pub mod handlers;
pub mod models;
pub mod settings;
pub mod writer;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/",
            axum::routing::get(handlers::list).post(handlers::create),
        )
        // Literal segments are registered BEFORE `/:id`: axum matches in registration order, so a
        // fixed path placed after a param would be parsed as an id.
        .route(
            "/:id",
            axum::routing::get(handlers::get_one)
                .patch(handlers::update)
                .delete(handlers::delete_one),
        )
        .route("/:id/complete", axum::routing::post(handlers::complete))
        .route("/:id/reopen", axum::routing::post(handlers::reopen))
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
