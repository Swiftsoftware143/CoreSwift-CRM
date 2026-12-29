//! MONEY LEFT ON THE TABLE (kanban t_8b1f5c98) — ONE screen, FOUR groups of people an account is
//! leaving money on, in a strict order:
//!
//! 1. **Unpaid invoices** — past the due date — the amount still owed (reads the `invoices` table
//!    when this build has one, Card 6).
//! 2. **Open quotes** — sent and not accepted, or expired in the last 90 days — the quote total
//!    (reads `quotes` when this build has one, Card 4).
//! 3. **Stalled deals** — open with no activity for 30 days — the deal value.
//! 4. **Quiet leads** — no activity for 60 days and never bought — a labelled ESTIMATE only.
//!
//! ## One person, one group
//! Every person appears in the FIRST group that fits, in the order above: a person with an unpaid
//! invoice and an old quote is listed under unpaid invoices and nowhere else.
//!
//! ## What is never added together
//! Money owed (invoices, quotes) and the quiet-lead ESTIMATE are never summed into one figure, and
//! neither is a deal value. Each group carries its own total, per currency. The estimate is shown
//! only when the account's own last 12 months hold at least 10 won deals and 30 closed deals;
//! below that the screen shows the count and no dollar value.
//!
//! ## Nothing sends
//! "Create follow-up" writes ONE plain `agent_drafts` row (agent `next_step`, channel `email`) that
//! waits in the Approvals queue — the queue's own Approve is the one send door. Pressing it twice
//! is one draft (a partial unique index on `meta->>'money_left_key'`).
//!
//! Two mounts, ONE handler set: [`routes`] carries no credential layer and is nested under
//! `/api/v1` (issued key or console session) and under `/api/money-left` behind the session
//! middleware (see `main.rs`).

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The arms, WITHOUT a credential layer — mounted by the console router below and by the `/api/v1`
/// door, which admits a key or a session at one middleware.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/report", routing::get(handlers::report))
        .route("/follow-up", routing::post(handlers::follow_up))
}

/// The console mount: a signed-in session, the same `auth_middleware` every console screen uses.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}
