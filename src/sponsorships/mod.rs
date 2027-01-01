//! SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16).
//!
//! One record per sponsor, city (an ad-slot calendar) and placement (one of its positions):
//! start date, end date, status — created from every ad-slot booking, never by hand only.
//!
//! * **The record** — `sponsorships`: sponsor, city, placement, start date, end date (the LAST
//!   booked slot), status Upcoming / Active / Ended / Rebooked. A sponsorship NEVER renews and
//!   never charges: there is no charge code in this module at all.
//! * **The reminders** — ending reminders per sponsorship at 30, 14 and 7 days before the end
//!   date (a workspace can add a day through its "Sponsorship ending" automation rules), scheduled
//!   FROM the record. Adding a later slot moves the end date and the reminders move with it;
//!   rebooking cancels the ones that are left.
//! * **The emails** carry real merge fields — sponsor city, placement, end date and a rebook link
//!   that opens the right city's calendar on that placement. If any of those is blank the message
//!   is HELD and a task is created for David: a blank or a raw `{{field}}` never leaves.
//! * **Triggers** — `SponsorshipEnding` (the last booked day arrived without a rebooking) and
//!   `SponsorshipRebooked` (the same sponsor booked the same city with a later end date).
//! * **ONE Lapsed Sponsors list** per workspace (David, 2026-12-28) with a CITY TAG on each person
//!   — not one list per city. The day after a sponsorship ends without a rebooking the sponsor
//!   joins that list and carries the city's own tag.
//! * **A record with no end date** gets no reminder and no email; David gets a task to add one.

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The console / issued-key arms without a credential layer. Mounted under `/api/sponsorships`
/// (session middleware) and `/api/v1/sponsorships` (issued key or session).
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/",
            routing::get(handlers::list_sponsorships).post(handlers::create_sponsorship),
        )
        .route("/report", routing::get(handlers::sponsorship_report))
        .route("/run-due", routing::post(handlers::run_due))
        .route("/:id", routing::get(handlers::get_sponsorship))
        .route("/:id/end-date", routing::post(handlers::set_end_date))
}

/// The console mount: a signed-in session.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state,
        crate::auth::middleware::auth_middleware,
    ))
}
