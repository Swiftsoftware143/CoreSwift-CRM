//! SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15).
//!
//! The subscription record, its reminders, the renewal charge job and the customer's own page.
//!
//! WHAT THIS MODULE OWNS
//!   * **The record** — a CoreSwift sale of a recurring item writes ONE subscription: plan, price,
//!     start, renewal date, trial end, the card's own details (last four, expiry), status
//!     (Trial / Active / Past due / Paused / Canceling / Canceled). Sibling-app sync keeps writing
//!     its own rows; both share the table.
//!   * **The reminders** — scheduled FROM the record, never set up per customer: yearly renewal 30
//!     and 7 days before; monthly renewal 3 days before (where a lawyer-approved location rule
//!     requires it, or the customer asked); trial ending 3 days before the first charge; a price
//!     increase at least 30 days before; card expiring 30 and 7 days before; payment received right
//!     away. Every message is a SERVICE message (the message cap and sales stop rules never block
//!     it, and it carries no sales offer). Each renewal reminder names the plan, the amount, the
//!     renewal date, the card's last four digits and a direct link to cancel.
//!   * **The charge job** — charges each subscription on its renewal date through the saved card
//!     handle, records the charge as a purchase (so revenue and attribution are right), advances
//!     the period. ONE charge per renewal period: the ledger claims a unique idempotency key per
//!     period, so running the job twice charges once. A failed payment notifies the customer,
//!     retries on days 1, 3, 5 and 7 with a link to update the card, pauses the subscription when
//!     all fail (data kept), and never retries when the processor says not to.
//!   * **The customer page** — `/s/<token>`: see the plan, update the card, change plan, pause,
//!     resume, cancel online in one click from any reminder. Cancelling asks ONE optional reason,
//!     offers ONE matching option, and keeps the cancel button visible throughout.
//!   * **The legal record** — the terms each customer accepted and every notice sent
//!     (`subscription_notices`), kept verbatim.
//!   * **The report** — active subscriptions, monthly recurring revenue, new, canceled and
//!     recovered payments.
//!
//! DAVID'S DECISION 4 (2026-12-28): auto-renewing subscriptions are OWN TESTING ONLY until the
//! renewal notices, consent and cancellation wording are lawyer-approved. A portfolio/owner
//! workspace (`tenants.is_portfolio`) may run the full renewal machinery; any other workspace's
//! reminders are skipped and its renewals are never charged until `subscription_settings` carries
//! a lawyer approval and `auto_renew_live`. A recurring item cannot go on sale before its reminder
//! copy and timing are approved, and a non-owner workspace cannot put an auto-renewing item on sale
//! at all yet.

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The console / issued-key arms without a credential layer. Mounted under `/api/subscriptions`
/// (session middleware) and `/api/v1/subscriptions` (issued key or session).
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", routing::get(handlers::list_subscriptions))
        .route("/report", routing::get(handlers::subscription_report))
        .route("/settings", routing::get(handlers::get_settings))
        .route(
            "/reminders/preview",
            routing::get(handlers::reminders_preview),
        )
        .route(
            "/reminders/approve",
            routing::post(handlers::reminders_approve),
        )
        .route("/retention", routing::get(handlers::retention_list))
        .route("/retention/:kind", routing::post(handlers::retention_set))
        .route("/run-due", routing::post(handlers::run_due))
        .route("/:id", routing::get(handlers::get_subscription))
        .route("/:id/cancel", routing::post(handlers::cancel_subscription))
        .route("/:id/pause", routing::post(handlers::pause_subscription))
        .route("/:id/resume", routing::post(handlers::resume_subscription))
        .route("/:id/change-price", routing::post(handlers::change_price))
        .route(
            "/:id/renewal-date",
            routing::post(handlers::set_renewal_date),
        )
        .route("/:id/reminders", routing::patch(handlers::patch_reminders))
}

/// The console mount: a signed-in session.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state,
        crate::auth::middleware::auth_middleware,
    ))
}

/// The customer's anonymous arms: the portal token in the path is the credential and answers ONE
/// subscription of ONE workspace.
pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/:token", routing::get(handlers::public_subscription))
        .route(
            "/:token/cancel-offer",
            routing::post(handlers::public_cancel_offer),
        )
        .route("/:token/cancel", routing::post(handlers::public_cancel))
        .route("/:token/pause", routing::post(handlers::public_pause))
        .route("/:token/resume", routing::post(handlers::public_resume))
        .route(
            "/:token/change-plan",
            routing::post(handlers::public_change_plan),
        )
        .route(
            "/:token/update-card",
            routing::post(handlers::public_update_card),
        )
        .route(
            "/:token/monthly-reminders",
            routing::post(handlers::public_monthly_reminders),
        )
}
