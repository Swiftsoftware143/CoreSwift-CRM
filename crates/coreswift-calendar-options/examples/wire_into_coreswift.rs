//! How CoreSwift wires the add-on in. Build-checked with:
//! `cargo build --example wire_into_coreswift --features postgres`
//!
//! Replace every `todo!()` with a call into CoreSwift's existing code. Don't run this file as is.

use std::sync::Arc;

use async_trait::async_trait;
use axum::{Router, middleware};
use coreswift_calendar_options::error::Result;
use coreswift_calendar_options::host::*;
use coreswift_calendar_options::model::*;
use coreswift_calendar_options::pg::PgStore;
use coreswift_calendar_options::time::Interval;
use coreswift_calendar_options::{api, engine_from_env, spawn_webhook_worker};

/// CoreSwift's side. Each method calls code CoreSwift already has.
struct CoreSwiftAdapter {
    pool: sqlx::PgPool,
}

#[async_trait]
impl CoreSwiftHost for CoreSwiftAdapter {
    async fn calendar(&self, _calendar_id: &str) -> Result<Option<HostCalendar>> {
        // SELECT from CoreSwift's calendars table: tenant, name, type, time zone, weekly hours,
        // default length, price, per-day price, minimum notice, booking window.
        // Map CoreSwift's type names: Calendly-style -> Appointment, ad/capacity slots -> Inventory,
        // date range -> DateRange.
        let _ = &self.pool;
        todo!()
    }
    async fn list_calendars(&self, _tenant_id: &str) -> Result<Vec<HostCalendar>> {
        todo!()
    }
    async fn calendar_busy(&self, _calendar_id: &str, _window: Interval) -> Result<Vec<Interval>> {
        // Existing bookings and blocks on this calendar (including "look busy" blocks).
        todo!()
    }
    async fn staff_external_busy(
        &self,
        _staff: &StaffMember,
        _window: Interval,
    ) -> Result<Vec<Interval>> {
        // Optional: the staff member's own CoreSwift calendar or synced calendar. Empty is fine.
        Ok(vec![])
    }
    async fn list_slots(&self, _calendar_id: &str, _window: Interval) -> Result<Vec<HostSlot>> {
        // Published slots with remaining capacity, from the existing slots table.
        todo!()
    }
    async fn slot(&self, _slot_id: &str) -> Result<Option<HostSlot>> {
        todo!()
    }
    async fn upsert_contact(
        &self,
        _tenant_id: &str,
        _c: &Customer,
        _l: Option<&CustomerLocation>,
    ) -> Result<Option<String>> {
        // CoreSwift's existing "find contact by email/phone or create" used by the booking page.
        todo!()
    }
    async fn create_booking(&self, _req: &HostBookingRequest) -> Result<HostBooking> {
        // CoreSwift's existing booking insert. For slots, keep the atomic seat take:
        //   UPDATE <slots> SET remaining = remaining - $seats WHERE id = $slot AND remaining >= $seats
        // and refuse when 0 rows changed. Store staff_ids / service / series_id on the row if
        // CoreSwift has columns for them (optional).
        todo!()
    }
    async fn reschedule_booking(&self, _booking_id: &str, _new: &HostReschedule) -> Result<()> {
        // Update the booking's time or dates. For a slot move, in one transaction: take seats on the
        // new slot (same atomic UPDATE), give them back on the old one.
        todo!()
    }
    async fn cancel_booking(&self, _booking_id: &str) -> Result<()> {
        // Existing cancel (gives slot seats back).
        todo!()
    }
    async fn on_booking_event(&self, _event: BookingEvent, _booking: &BookingRecord) -> Result<()> {
        // Fire the same CoreSwift automation trigger the booking page fires today. Automations keep
        // their own on/off switches; this crate sends nothing to customers itself.
        Ok(())
    }
    async fn authorize(
        &self,
        _ctx: Option<&AuthContext>,
        _calendar_id: Option<&str>,
        _access: Access,
    ) -> Result<()> {
        // Manage: ctx must be signed in and own calendar_id (when given).
        // PublicBook: the calendar must be published.
        todo!()
    }
}

/// CoreSwift's own sign-in check goes here; it must insert AuthContext for owner routes.
async fn coreswift_auth(
    mut req: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    // let user = existing_session_lookup(&req)?;
    req.extensions_mut().insert(AuthContext {
        tenant_id: "from-session".into(),
        user_id: None,
    });
    next.run(req).await
}

#[allow(dead_code)]
async fn build(pool: sqlx::PgPool) -> Router {
    let store = Arc::new(PgStore::new(pool.clone()));
    store.migrate().await.expect("calendar options migrations"); // or copy the SQL into CoreSwift's migrations
    let host = Arc::new(CoreSwiftAdapter { pool });
    let engine = Arc::new(engine_from_env(store, host));

    // Sends queued webhooks to URLs account owners added. Remove this line to hold them.
    spawn_webhook_worker(engine.clone(), std::time::Duration::from_secs(15));

    Router::new()
        .nest(
            "/api",
            api::owner_router(engine.clone()).layer(middleware::from_fn(coreswift_auth)),
        )
        .nest("/api", api::widget_router(engine.clone()))
        .merge(api::public_api_router(engine.clone())) // /v1/...
        .merge(api::feed_router(engine.clone())) // /ical/{token}
        .merge(api::mcp_router(engine)) // /mcp for agents
}

fn main() {
    println!("This file only shows the wiring. See INSTALL.md.");
}
