//! # coreswift-calendar-options
//!
//! Drop-in add-on for CoreSwift's calendar. It keeps CoreSwift's three calendar types
//! (appointment, inventory/ad slots, date range) and adds, on top of them:
//!
//! 1. **Round robin**: bookings rotate across staff or go to whoever is free.
//! 2. **Collective**: a time is offered only when every required person is free.
//! 3. **Recurring**: a weekly or monthly visit booked once and repeated.
//! 4. **Service menu**: one calendar, several services, each with its own length and price.
//! 5. **Group seats**: one booking can take several seats on a capacity slot.
//!
//! Plus **service-area routing** for countrywide subcontractor dispatch (zip, radius, state,
//! county), a **manual dispatch** queue when nobody covers an address, and **connect your own
//! app**: account API keys, a `/v1` booking API, signed webhooks, iCal feeds and an MCP server
//! for agents.
//!
//! CoreSwift plugs in by implementing [`host::CoreSwiftHost`]; storage is [`store::OptionsStore`]
//! (`pg::PgStore` with the "postgres" feature). See INSTALL.md.

#![allow(clippy::type_complexity, clippy::too_many_arguments)]

pub mod api;
pub mod engine;
pub mod error;
pub mod host;
pub mod ical;
pub mod keys;
pub mod memory;
pub mod model;
pub mod recurring;
pub mod store;
pub mod territory;
pub mod time;
pub mod webhooks;

#[cfg(feature = "postgres")]
pub mod pg;

pub use engine::{Engine, spawn_webhook_worker};
pub use error::{CalError, Result};

use std::sync::Arc;

/// The usual way to build the engine: every feature on (any can be turned off with
/// `CALENDAR_FEATURE_<NAME>=off`), real HTTPS webhook delivery when the "http" feature is built.
pub fn engine_from_env(
    store: Arc<dyn store::OptionsStore>,
    host: Arc<dyn host::CoreSwiftHost>,
) -> Engine {
    #[cfg(feature = "http")]
    let transport: Arc<dyn webhooks::WebhookTransport> = Arc::new(webhooks::HttpsTransport);
    #[cfg(not(feature = "http"))]
    let transport: Arc<dyn webhooks::WebhookTransport> = Arc::new(webhooks::NoTransport);
    Engine::new(store, host, model::FeatureSwitches::from_env(), transport)
}
