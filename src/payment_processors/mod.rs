//! Payment processors — THREE selectable slots and ONE active processor per workspace (kanban t_4241f51d).
//!
//! Why this exists. Every money path in the fleet was built around ONE provider, and the owner is now
//! choosing between Stripe direct, NMI and Electronic Payments (EPI). He may drop the old hosted-link
//! vendor entirely. Rather than bake a processor into code, the choice is a SETTING: each workspace may
//! hold all three slots, exactly one of them is active for checkout, and switching is one request.
//!
//! What this module owns:
//!   * the three slots, stored in `provider_keys` beside every other credential. The primary secret is
//!     `api_key` (sealed `enc:v1:` per tenant) and the companion credentials live one-per-value in
//!     `provider_keys.secrets`, sealed the same way. Nothing here is ever logged or returned in clear —
//!     reads answer `api_key_masked` and `secrets_masked`, and only the ADMIN of the account can ask.
//!   * the active-processor setting (`payment_processor_settings`, one row per workspace).
//!   * a TEST CONNECTION per slot that never moves money: Stripe's `GET /v1/account`, NMI's read-only
//!     query API, and EPI/Merchant360's `GET /me`.
//!   * one signed receiver per provider. Each refuses an unsigned, forged or stale delivery with a 4xx
//!     BEFORE parsing the body, and a signed event is RECORDED, never acted on — no money state changes
//!     here. A receiver for a processor that is configured but NOT active answers 409 in words, which is
//!     what makes "switching the active processor changes which receiver is consulted" observable.
//!
//! Deliberately out of scope: prices, charging, subscriptions. This card makes the processor a setting.

pub mod adapters;
pub mod fulfil;
pub mod slots;
pub mod test_connection;
pub mod webhooks;

use crate::AppState;
use axum::{middleware, Router};

/// The account-admin surface. Session-authenticated, like every other console module; the seat of the
/// credential is `provider_keys`, which is why this lives next to it rather than inside billing.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        // GET  — the three slots, which is active, and the webhook address for each.
        // PUT  — choose the active processor (a setting, not a deploy).
        .route(
            "/",
            axum::routing::get(slots::list_processors).put(slots::set_active),
        )
        // POST — prove one slot's credentials with a call that cannot move money.
        .route(
            "/:provider/test",
            axum::routing::post(test_connection::test_processor),
        )
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        // The SAME plan gate as the provider-keys screen beside it: this surface IS that screen's
        // payment section, so a plan without provider keys cannot reach it either.
        .layer(middleware::from_fn_with_state(
            crate::features::FeatureGate::new(state.db.clone(), "provider_keys", "Provider keys"),
            crate::features::gate_mw,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
}
