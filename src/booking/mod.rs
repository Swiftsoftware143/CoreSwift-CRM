//! CoreSwift booking engine.
//!
//! One engine, several calendar types (`CalendarKind`): appointment, inventory (ad slots), date_range.
//! Mount it from the host app:
//!
//! ```ignore
//! let app = Router::new()
//!     .nest("/api/booking", booking::admin_router(pool.clone()).layer(your_auth_layer)) // must insert Extension<TenantId>
//!     .nest("/public/booking", booking::public_router(pool.clone()));
//! ```

pub mod account;
pub mod ad_flow;
pub mod ad_mail;
pub mod availability;
pub mod calculator;
pub mod capture;
pub mod error;
pub mod handlers;
pub mod models;
pub mod notify;
pub mod pricing;
pub mod service;
pub mod tenant;

pub use error::BookingError;
pub use models::{CalendarKind, TenantId};

use axum::{
    routing::{get, patch, post, put},
    Router,
};
use handlers as h;
use sqlx::PgPool;

/// Authenticated routes. The host's auth middleware must insert `Extension(TenantId(..))`.
pub fn admin_router(pool: PgPool) -> Router {
    Router::new()
        .route(
            "/calendars",
            get(h::list_calendars).post(h::create_calendar),
        )
        // what this booking address does at its root
        .route("/host", get(h::get_host).put(h::set_host))
        // ONE READ FOR A WHOLE ACCOUNT (ZaarHub, 2026-11-23): every calendar with its workspace, own
        // domain, positions, tag rule and list rule — and the problems worth looking at. Mounted
        // BEFORE /calendars/:id so the word "summary" is never read as a calendar id.
        .route("/calendars/summary", get(h::calendars_summary))
        .route(
            "/calendars/:id",
            get(h::get_calendar).patch(h::update_calendar),
        )
        // THE MIRROR (kanban t_49566d49). GET: is this calendar connected, what busy time does it
        // own, and which of my slots is it blocking. POST: sync now (push + pull, retrying failures).
        // Mounted under the booking engine's own auth so the console and the engine agree on tenancy.
        .route(
            "/calendars/:id/external-calendar",
            get(crate::calendar_sync::get_external_calendar)
                .post(crate::calendar_sync::post_external_calendar),
        )
        // COPY A CALENDAR INTO ANOTHER WORKSPACE (David, 2026-11-23). The console talks to THIS
        // module (/api/booking), so the door has to be here — the same implementation the legacy
        // /api/bookings route calls, never a second copy of it.
        .route("/calendars/:id/clone", post(h::clone_calendar))
        .route("/calendars/:id/resources", post(h::create_resource))
        // the operator filling a position by hand (phone, invoice, a sponsor who never opens the page)
        .route("/calendars/:id/bookings", post(h::admin_create_booking))
        .route("/calendars/:id/bundles", post(h::create_bundle))
        // who hears about a booking, and when to remind
        .route(
            "/calendars/:id/notifications",
            get(h::get_notifications).put(h::set_notifications),
        )
        // Can a customer book this calendar right now, and if not why (David, 2026-11-20).
        .route("/calendars/:id/readiness", get(h::readiness))
        // What an owner pastes into their payment provider, and how to rotate it (2026-11-25).
        .route("/calendars/:id/payment-wiring", get(h::get_payment_wiring))
        .route(
            "/calendars/:id/payment-wiring/rotate",
            post(h::rotate_payment_key),
        )
        // What the customer's confirmation says, and the account's own wording for it (2026-11-24).
        .route(
            "/calendars/:id/confirmation-email",
            get(h::get_confirmation_email).put(h::put_confirmation_email),
        )
        .route("/calendars/:id/availability", get(h::admin_availability))
        // WHAT THE BUYER SEES, with the limits applied — the console renders this instead of
        // describing the settings, so console and public page cannot disagree.
        .route("/calendars/:id/buyer-preview", get(h::buyer_preview))
        // WHAT A BOOKING DOES TO THE CRM (David, 2026-11-26): every tag it applies, and every list it
        // puts the person on. Many of each - a purchase is the product, the city and "hot lead", and the
        // person belongs on a nurture list and a customer list.
        .route(
            "/calendars/:id/capture",
            get(h::get_capture).put(h::put_capture),
        )
        // WHAT THE FORM ASKS, AND WHICH ANSWERS ARE MANDATORY (David, 2026-11-23).
        .route(
            "/calendars/:id/form-fields",
            get(h::list_form_fields).post(h::create_form_field),
        )
        .route(
            "/form-fields/:id",
            patch(h::update_form_field).delete(h::delete_form_field),
        )
        .route("/calendars/:id/orders", get(h::list_orders))
        // CARD 19 REMAINDER — the waiting list and the private crew links (kanban t_506b5608).
        .route("/calendars/:id/waiting-list", get(h::list_waiting))
        .route(
            "/waiting-list/:id",
            axum::routing::delete(h::delete_waiting),
        )
        .route(
            "/calendars/:id/crew-links",
            get(h::list_crew_links).post(h::create_crew_link),
        )
        .route(
            "/crew-links/:id",
            axum::routing::delete(h::revoke_crew_link),
        )
        .route("/resources/:id/availability-rules", put(h::set_rules))
        // AN EXISTING POSITION CAN BE CORRECTED OR REMOVED (ZaarHub, 2026-11-23): a mis-priced slot
        // used to be un-fixable once created — the console offered only "Slots".
        .route(
            "/resources/:id",
            patch(h::update_resource).delete(h::delete_resource),
        )
        .route("/resources/:id/slots/generate", post(h::generate_slots))
        // One run, several positions (2026-11-23): the generator used to target the first position
        // only, so three of four products could never get dates.
        .route(
            "/calendars/:id/slots/generate",
            post(h::generate_slots_for_calendar),
        )
        .route("/slots/:id", patch(h::update_slot))
        .route(
            "/orders/:id",
            get(h::admin_get_order).delete(h::delete_test_order),
        )
        .route("/orders/:id/confirm", post(h::confirm_order))
        // The operator records whether the booking happened; a no-show starts the re-book arm.
        .route("/orders/:id/attendance", post(h::mark_attendance))
        // Money that arrived outside the app (cash, transfer, cheque): record it AND confirm, in one
        // action, so a workspace never has a paid booking stuck in `held` (David, 2026-12-01).
        .route("/orders/:id/mark-paid", post(h::mark_order_paid))
        .route("/orders/:id/cancel", post(h::cancel_order))
        // CARD 19 — THE AD AFTER THE INSTRUCTIONS: the sorting tray, the operator's decisions, the
        // design our team makes, and the three choices when no ad arrives by the deadline.
        .route("/calendars/:id/ad-replies", get(ad_flow::get_tray))
        .route("/ad-replies/:id/assign", post(ad_flow::post_assign))
        .route("/ad-replies/:id/dismiss", post(ad_flow::post_dismiss))
        .route("/orders/:id/ad/action", post(ad_flow::post_ad_action))
        .route("/orders/:id/ad/design", post(ad_flow::post_design_file))
        .route(
            "/orders/:id/ad/missing-choice",
            post(ad_flow::post_missing_choice),
        )
        .with_state(pool)
}

/// Unauthenticated routes for booking pages and embeds. Put rate limiting in front of these.
pub fn public_router(pool: PgPool) -> Router {
    Router::new()
        .route("/c/:slug", get(h::public_calendar))
        .route("/c/:slug/availability", get(h::public_availability))
        // What the page is showing and why — the line that tells a visitor more dates open later.
        .route("/c/:slug/limits", get(h::public_limits))
        .route("/c/:slug/form", get(h::public_form))
        .route("/c/:slug/quote", post(h::public_quote))
        // THE PRICE CALCULATOR (kanban t_e5e36ed6): the decision tree this page's owner chose, and
        // the price the SERVER computes for the answers. Public because the page it belongs to is.
        .route(
            "/c/:slug/calculator",
            get(h::public_calculator).post(h::public_calculator_price),
        )
        .route("/c/:slug/orders", post(h::public_create_order))
        // RETIRED (kanban t_8bba7f5d, 2026-12-02): `GET /orders/:id` was a public read of any order by
        // its uuid with NO consumer — the booking page posts an order and asks for its deposit, the
        // buyer's own screen is the signed manage link below, and no email ever carried this address.
        // An unauthenticated read that nothing links to is an enumeration surface, not a feature.
        // THE DEPOSIT, created by the workspace's own processor (kanban t_d1a19cf8). Public because the
        // buyer holds no session; the order id is the handle the booking page already has, and the row
        // itself decides whether a charge already exists.
        .route("/orders/:id/deposit", post(h::public_deposit))
        // CARD 19 — THE PRIVATE AD PAGE. One long random code per ORDER: it opens only that
        // booking, needs no login, and shows no prices and nobody else's booking.
        .route("/ad/:token", get(h::public_ad_page))
        .route("/ad/:token/upload", post(h::public_ad_upload))
        // CARD 19 — the sponsor approves the design our team made (or asks for a change) on the
        // same private page, and a mail provider hands us a reply on the calendar's inbound key.
        .route("/ad/:token/decision", post(ad_flow::public_ad_decision))
        .route("/ad-reply/:key", post(ad_flow::public_ad_reply))
        // A payment provider reports a completed sale. Public by necessity (a provider holds no
        // session), guarded by the calendar's own key — see handlers::public_payment_notice.
        .route("/payments/:provider", post(h::public_payment_notice))
        // RETIRED (kanban t_8bba7f5d, 2026-12-02): `PUT .../bookings/:booking_id/creative` was the
        // artwork-upload arm and nothing ever called it — the confirmation email asks the sponsor to
        // REPLY with the artwork (src/email.rs, "YOUR AD — ACTION NEEDED"), which is the flow that
        // actually runs. Keeping a public write door for a flow nobody uses is surface without a user.
        // The manage link: the customer reschedules, cancels or rebooks with no account. The token
        // IS the credential and it is scoped to one order.
        // the root of a booking address: redirect where the owner said, or list what is bookable
        .route("/host", get(h::public_host))
        // THE POWERED-BY BADGE, ON THE DOOR A BOOKING PAGE CAN ACTUALLY REACH (ARCHITECTURE 4.18,
        // measured 2026-12-11). A booking host proxies ONLY `/api/public/booking/`, so the calendar
        // host's `/api/public/calendar/site` answers nginx's 404 here and the footer never painted.
        .route("/badge", get(h::public_badge))
        .route("/manage/:token", get(h::manage_view))
        .route("/manage/:token/cancel", post(h::manage_cancel))
        .route("/manage/:token/reschedule", post(h::manage_reschedule))
        .route("/manage/:token/rebook", post(h::manage_rebook))
        // CARD 19 REMAINDER (kanban t_506b5608) — the waiting list, the booking-link prefill and
        // the private crew links (the link token rides a fragment, the session a header).
        .route("/c/:slug/waiting-list", post(h::public_join_waiting))
        .route("/ref/:ref", get(h::public_booking_ref))
        .route("/crew/code", post(h::public_crew_code))
        .route("/crew/verify", post(h::public_crew_verify))
        .route("/crew/me", get(h::public_crew_me))
        .route("/crew/me/jobs/:id/state", post(h::public_crew_state))
        .route(
            "/crew/me/jobs/:id/photos",
            post(h::public_crew_photo_upload),
        )
        .route(
            "/crew/me/jobs/:id/photos/:photo_id",
            get(h::public_crew_photo_get),
        )
        .with_state(pool)
}
