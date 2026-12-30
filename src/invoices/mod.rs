//! Invoices and payments (kanban t_b921e0e6, Card 6).
//!
//! WHAT THIS MODULE OWNS
//!   * **Invoices** — a record with a number (INV-1001), line items, discount, tax, due date and an
//!     optional deposit. Made from scratch or from an accepted quote. Statuses: draft → sent → viewed
//!     → partly_paid → paid, with overdue, void and refunded. The server calculates every total in
//!     cents from the stored lines; the console, the customer page and the receipt all read the same
//!     numbers.
//!   * **The customer page** — `/i/<code>` (root level, anonymous: the 64-hex code is the credential)
//!     with a Pay button. Card details go straight to the processor's hosted page — CoreSwift never
//!     receives, stores or logs a card number, and the public pay arm refuses any card-shaped field.
//!   * **ONE payment connector** — `payments.rs`: charge (hosted page on NMI or Electronic Payments),
//!     refund, and payment updates (the signed receiver in `payment_processors::webhooks` calls
//!     `payments::apply_verified_payment`). Stripe and PayPal are NOT offered for new invoices; their
//!     code in `payment_processors` is untouched until David confirms nothing uses it.
//!   * **Record a payment** — cash, cheque or other, with the same money step as a card payment.
//!   * **Triggers** — InvoiceSent, InvoicePaid, InvoicePartlyPaid and InvoiceOverdue (after the
//!     chosen number of days past the due date).
//!   * **Discount codes** — `coupons.rs`: one code book per workspace (percent or amount off, an
//!     optional product, a total use limit, a per-buyer limit, an expiry and an on/off switch),
//!     applied on the payment link's checkout (the buyer types it and the price changes BEFORE
//!     paying) and on an invoice (the operator types it on the draft). The use counter is spent
//!     under the code's row lock, so a usage limit is atomic; a full refund gives the use back.
//!     Triggers: CouponApplied and CouponRedeemed.
//!   * **Payment links** — `links.rs`: a shareable checkout link (product or custom label + amount),
//!     one/two/three step checkout, optional/required address collection, expiry, use limit and its
//!     own attribution. A paid link creates the contact (when absent), the invoice, the payment and
//!     the purchase row so revenue is counted once.
//!
//! Two mounts share ONE handler set: [`routes`] carries no credential layer and is nested under
//! `/api/v1/invoices` (issued key or console session) and under `/api/invoices` behind the session
//! middleware. The customer doors are [`public_router`] and [`pay_links_public_router`] plus the
//! branded HTML pages at `/i/:code` and `/buy/:code`.

pub mod affiliates;
pub mod coupons;
pub mod delivery;
pub mod handlers;
pub mod links;
pub mod offers;
pub mod payments;
pub mod service;

use crate::AppState;
use axum::{middleware, routing, Router};

/// The console / issued-key arms, without a credential layer.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/",
            routing::get(handlers::list_invoices).post(handlers::create_invoice),
        )
        .route("/from-quote", routing::post(handlers::create_from_quote))
        .route(
            "/payment-links",
            routing::get(handlers::list_links).post(handlers::create_link),
        )
        .route(
            "/payment-links/:id",
            routing::get(handlers::get_link)
                .put(handlers::update_link)
                .delete(handlers::delete_link),
        )
        .route(
            "/:id",
            routing::get(handlers::get_invoice)
                .put(handlers::update_invoice)
                .delete(handlers::delete_invoice),
        )
        .route(
            "/coupons",
            routing::get(handlers::list_coupons).post(handlers::create_coupon),
        )
        .route(
            "/coupons/:id",
            routing::get(handlers::get_coupon)
                .put(handlers::update_coupon)
                .delete(handlers::delete_coupon),
        )
        // Order bumps and one-click upsells (kanban t_2cfbb71f, Card 6C).
        .route(
            "/offers",
            routing::get(handlers::list_offers).post(handlers::create_offer),
        )
        .route(
            "/offers/:id",
            routing::get(handlers::get_offer)
                .put(handlers::update_offer)
                .delete(handlers::delete_offer),
        )
        .route(
            "/:id/offers/:decision_id/refund",
            routing::post(handlers::refund_offer),
        )
        // The affiliate program (kanban t_7ed58583, Card 6E): the affiliate book and its link,
        // the program settings (window, minimum payout), the commission ledger and approvals,
        // and the payout view + mark-paid.
        .route(
            "/affiliates",
            routing::get(affiliates::list_affiliates_handler)
                .post(affiliates::create_affiliate_handler),
        )
        .route(
            "/affiliates/settings",
            routing::get(affiliates::get_settings_handler).put(affiliates::put_settings_handler),
        )
        .route(
            "/affiliates/payouts",
            routing::get(affiliates::payout_view_handler).post(affiliates::mark_paid_handler),
        )
        .route(
            "/affiliates/commissions",
            routing::get(affiliates::list_commissions_handler),
        )
        .route(
            "/affiliates/commissions/:id/approve",
            routing::post(affiliates::approve_commission_handler),
        )
        .route(
            "/affiliates/:id",
            routing::get(affiliates::get_affiliate_handler)
                .put(affiliates::update_affiliate_handler),
        )
        // Digital delivery (kanban t_134285b1, Card 6F): a product's deliverables (private R2
        // files or a link) and the per-purchase download access (revoke / restore / resend).
        .route(
            "/deliverables",
            routing::get(delivery::list_deliverables_handler),
        )
        .route(
            "/deliverables/files/:file_id",
            routing::delete(delivery::remove_file_handler),
        )
        .route(
            "/deliverables/:product_id",
            routing::put(delivery::save_product_delivery_handler),
        )
        // The upload arm carries its own body limit: an 8 MB deliverable arrives base64 in JSON
        // (about 11 MB), well past axum's 2 MB default.
        .route(
            "/deliverables/:product_id/files",
            routing::post(delivery::add_file_handler)
                .layer(axum::extract::DefaultBodyLimit::max(12 * 1024 * 1024)),
        )
        .route(
            "/deliverables/:product_id/links",
            routing::post(delivery::add_link_handler),
        )
        .route(
            "/deliveries",
            routing::get(delivery::list_deliveries_handler),
        )
        .route(
            "/deliveries/:id",
            routing::get(delivery::get_delivery_handler),
        )
        .route(
            "/deliveries/:id/revoke",
            routing::post(delivery::revoke_handler),
        )
        .route(
            "/deliveries/:id/restore",
            routing::post(delivery::restore_handler),
        )
        .route(
            "/deliveries/:id/resend",
            routing::post(delivery::resend_handler),
        )
        .route("/:id/send", routing::post(handlers::send_invoice))
        .route("/:id/void", routing::post(handlers::void_invoice))
        .route("/:id/payments", routing::post(handlers::record_payment))
        .route("/:id/refund", routing::post(handlers::refund_payment))
}

/// The console mount: a signed-in session.
pub fn router(state: AppState) -> Router<AppState> {
    routes().layer(middleware::from_fn_with_state(
        state.clone(),
        crate::auth::middleware::auth_middleware,
    ))
}

/// The customer's anonymous invoice arms (long random code; no account, no session).
pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/:code", routing::get(handlers::public_invoice))
        .route("/:code/pay", routing::post(handlers::public_pay))
        // The one-click upsell's own two buttons, after the invoice is paid (kanban t_2cfbb71f).
        .route(
            "/:code/upsell/:offer_id/accept",
            routing::post(handlers::public_upsell_accept),
        )
        .route(
            "/:code/upsell/:offer_id/decline",
            routing::post(handlers::public_upsell_decline),
        )
}

/// The affiliate's own statement (kanban t_7ed58583): the token is the credential.
pub fn affiliates_public_router() -> Router<AppState> {
    Router::new().route("/:token", routing::get(affiliates::public_statement))
}

/// The buyer's anonymous delivery arms (kanban t_134285b1, Card 6F): the per-purchase code in the
/// path is the credential. `GET /:code` is the receipt + downloads as JSON (the page renders the
/// same data), `POST /:code/resend` re-mails the receipt with its one private link.
pub fn deliveries_public_router() -> Router<AppState> {
    Router::new()
        .route("/:code", routing::get(delivery::public_json))
        .route("/:code/resend", routing::post(delivery::public_resend))
}

/// The buyer's anonymous payment-link arms (long random code; no account, no session).
pub fn pay_links_public_router() -> Router<AppState> {
    Router::new()
        .route("/:code", routing::get(handlers::public_link))
        .route("/:code/coupon", routing::post(handlers::public_link_coupon))
        .route("/:code/start", routing::post(handlers::public_link_start))
        // "Lost your receipt?" on the checkout page: sends the receipt (with its download link) to
        // the address on the paid purchase for THIS link. Always the same answer.
        .route(
            "/:code/resend-receipt",
            routing::post(delivery::resend_from_link),
        )
}
