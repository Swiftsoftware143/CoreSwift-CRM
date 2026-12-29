//! # flow-canvas
//!
//! Block-map automation canvas for CoreSwift CRM. Steps are blocks joined by
//! lines, with branches. Built as a shared component: CoreSwift plugs in its
//! contacts, mailer, calendars and AI through the traits in [`host`] and
//! [`ai`], and Agent Hub or MissedCall Respondr can reuse the same crate later
//! with their own host.
//!
//! Rules built in:
//! - The feature ships switched on (`EngineConfig::enabled = true`), but no
//!   automation runs until a user publishes it and turns it on. Templates and
//!   new flows are always drafts.
//! - Email goes through CoreSwift's mailer; texts and calls go to MissedCall
//!   Respondr. Both respect CoreSwift's message cap.
//! - Every outside action carries an idempotency key, so a retry never sends twice.
//! - Every read and write is scoped to the tenant.

pub mod ai;
pub mod api;
pub mod engine;
pub mod host;
pub mod import;
pub mod model;
pub mod nodes;
pub mod ops;
pub mod render;
pub mod store;
#[cfg(feature = "postgres")]
pub mod store_pg;
pub mod templates;
pub mod testrun;
pub mod ui;
pub mod validate;

use std::sync::Arc;

pub use engine::{Engine, EngineConfig, TriggerEvent};
pub use host::Integrations;
pub use model::*;

/// Everything wired together. Build once at start-up.
pub struct Canvas {
    pub engine: Arc<engine::Engine>,
    pub state: api::CanvasState,
}

impl Canvas {
    pub fn new(store: Arc<dyn store::FlowStore>, integrations: Integrations, cfg: EngineConfig, templates: templates::TemplateLibrary) -> Self {
        let engine = Arc::new(engine::Engine::new(store.clone(), integrations, cfg));
        let state = api::CanvasState { store, engine: engine.clone(), templates: Arc::new(templates) };
        Self { engine, state }
    }

    /// The REST API, to nest under e.g. "/api/automations".
    pub fn api_router(&self) -> axum::Router {
        api::router(self.state.clone())
    }

    /// The canvas screen, to nest under e.g. "/automations/canvas".
    pub fn ui_router(&self, api_base: &str, asset_base: &str) -> axum::Router {
        ui::router(ui::UiConfig { api_base: api_base.into(), asset_base: asset_base.into() })
    }

    /// Starts the background worker (moves due contacts every few seconds, date starts hourly).
    pub fn spawn_worker(&self, every: std::time::Duration) -> tokio::task::JoinHandle<()> {
        self.engine.clone().spawn_worker(every)
    }
}
