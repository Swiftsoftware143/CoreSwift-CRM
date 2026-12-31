//! THE DISPATCH ARM (kanban t_e5e36ed6, David 2026-12-30) — the fulfilment half of a booking.
//!
//! CoreSwift owns the BOOKING; dispatch owns the WORK. The directory (ZaarHub's "Best of" lane)
//! writes a job here the moment one of its bookings is made, and reads the job's status back:
//!
//! * `POST /api/v1/jobs` — create one job from a booking, IDEMPOTENT per booking id
//! * `GET  /api/v1/jobs/:id` — the job's status, proof and payout
//! * `GET  /api/v1/jobs` — this workspace's jobs
//! * `GET  /api/v1/contractors` — the subcontractors behind the "Best of" tab
//! * `GET  /api/v1/contractors/:id` and `/jobs` — one subcontractor with their work history
//! * `POST /api/v1/jobs/:id/assign | accept | en-route | start | proof | complete | payout/settle`
//! * outbound `job.status_changed` on every move, onto the workspace's OWN signed webhooks (the
//!   same delivery, retries and log that already carry `booking.created`) — so the directory
//!   SUBSCRIBES and needs no inbound receiver of its own.
//!
//! SHIPS OFF: [`service::dispatch_enabled`] reads `tenants.settings -> dispatch -> enabled`
//! (absent = off). While it is off every job door answers 503 with one plain sentence and the
//! contractor list answers an empty list, so the directory can wire against honest answers before
//! anything is switched on, and activation is a setting rather than a code change.
//!
//! The credential — a workspace's issued key or a console session — decides the workspace; no
//! route here takes a workspace argument, so a key can never reach another account's jobs.

pub mod handlers;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The issued-key / session surface, mounted under `/api/v1` (the fleet-standard prefix) inside
/// [`crate::api_v1::router`], where ONE middleware accepts either credential.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/jobs",
            routing::get(handlers::list_jobs).post(handlers::create_job),
        )
        .route("/jobs/:id", routing::get(handlers::get_job))
        .route("/jobs/:id/assign", routing::post(handlers::assign_job))
        .route("/jobs/:id/accept", routing::post(handlers::accept_job))
        .route("/jobs/:id/en-route", routing::post(handlers::en_route_job))
        .route("/jobs/:id/start", routing::post(handlers::start_job))
        .route("/jobs/:id/proof", routing::post(handlers::add_proof))
        .route("/jobs/:id/complete", routing::post(handlers::complete_job))
        // THE JOB IS OFF: allowed until the work is finished, and every live subcontractor link for
        // it dies in the same breath (the portal door answers 404 from that moment).
        .route("/jobs/:id/cancel", routing::post(handlers::cancel_job))
        // OFFER-TO-ALL: one job to several subcontractors at once — the first to accept takes it and
        // every other offer closes at that instant (the accept is an atomic claim on the job row).
        .route(
            "/jobs/:id/offer-to-all",
            routing::post(handlers::offer_to_all),
        )
        .route(
            "/jobs/:id/payout/settle",
            routing::post(handlers::settle_payout),
        )
        .route(
            "/contractors",
            routing::get(handlers::list_contractors).post(handlers::create_contractor),
        )
        // A SUBCONTRACTOR'S RECORD AND THEIR WORK HISTORY (David 2026-12-31) — the jobs they were
        // given, newest first, with the counts: finished, and the mean rating customers gave them.
        .route("/contractors/:id", routing::get(handlers::get_contractor))
        .route(
            "/contractors/:id/jobs",
            routing::get(handlers::contractor_jobs),
        )
}

/// The per-account SWITCH (kanban t_e5e36ed6): whether dispatch is on for this account and how long
/// a subcontractor has to accept a job. It sits on its own `/dispatch/settings` path under the
/// issued-key surface so an agent reading it cannot mistake it for account-wide settings, and on
/// `/api/dispatch/settings` for the console — one handler, two doors.
pub fn settings_router() -> Router<AppState> {
    Router::new().route(
        "/settings",
        routing::get(handlers::get_settings).put(handlers::put_settings),
    )
}

/// PER-CALENDAR PRICING MODE + THE CALCULATOR (kanban t_e5e36ed6, David 2026-12-31): how each
/// booking calendar prices a job (fixed bands | computed | bundles), the owner's preview of the
/// arithmetic, and the off switch for one calendar. Two doors again — `/api/v1/dispatch/pricing`
/// for a key and `/api/dispatch/pricing` for the console.
pub fn pricing_router() -> Router<AppState> {
    Router::new()
        .route("/pricing", routing::get(handlers::list_pricing_calendars))
        .route(
            "/pricing/:calendar_id",
            routing::get(handlers::get_pricing)
                .put(handlers::put_pricing)
                .delete(handlers::delete_pricing),
        )
        .route(
            "/pricing/:calendar_id/quote",
            routing::post(handlers::quote_pricing),
        )
}

/// The console mount (`/api/dispatch`): a signed-in session only — the same handlers the issued-key
/// surface calls, so the screen can never do something the API cannot (or the reverse).
pub fn router(state: AppState) -> Router<AppState> {
    routes()
        .merge(settings_router())
        .merge(pricing_router())
        .layer(middleware::from_fn_with_state(
            state,
            crate::auth::middleware::auth_middleware,
        ))
}

/// The SUBCONTRACTOR'S surface (`/api/public/dispatch/portal`): no session, no key. The credential
/// is the `x-dispatch-token` HEADER (never a path segment or a query argument, so it cannot land in
/// an access log or a referrer) and it names one job and one subcontractor. Mounted outside the
/// guarded boundary on purpose, and named in `PUBLIC_ROUTES` so the boundary's census knows it is open.
pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/", routing::get(handlers::portal_job))
        .route("/accept", routing::post(handlers::portal_accept))
        .route("/en-route", routing::post(handlers::portal_en_route))
        .route("/start", routing::post(handlers::portal_start))
        .route("/proof", routing::post(handlers::portal_proof))
        .route("/checklist", routing::post(handlers::portal_checklist))
        .route("/complete", routing::post(handlers::portal_complete))
}

/// THE CUSTOMER'S SIGN-OFF (`/api/public/dispatch/signoff`): no session, no key — the
/// `x-dispatch-token` header carries the customer's link token. Two paths: the work being asked
/// about, and the customer's answer (a rating, and either a clean sign-off or a reported problem).
pub fn signoff_router() -> Router<AppState> {
    Router::new().route(
        "/",
        routing::get(handlers::signoff_job).post(handlers::signoff_submit),
    )
}
