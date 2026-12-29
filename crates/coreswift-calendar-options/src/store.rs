//! Storage for the add-on's own tables. `InMemoryStore` (tests) and `PgStore` (feature
//! "postgres", the SQL in migrations/postgres) both implement it.
//!
//! The one rule every implementation must keep: `claim` is all-or-nothing and two live claims for
//! the same staff member never overlap, even under concurrent requests. That is what stops a
//! staff member or subcontractor being double-booked.

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::error::Result;
use crate::model::*;
use crate::time::Interval;

#[async_trait]
pub trait OptionsStore: Send + Sync + 'static {
    // options
    async fn get_options(&self, calendar_id: &str) -> Result<Option<CalendarOptions>>;
    async fn put_options(&self, opts: &CalendarOptions) -> Result<()>;

    // staff
    async fn get_staff(&self, staff_id: &str) -> Result<Option<StaffMember>>;
    async fn list_tenant_staff(&self, tenant_id: &str) -> Result<Vec<StaffMember>>;
    async fn upsert_staff(&self, staff: &StaffMember) -> Result<()>;
    async fn link_staff(&self, link: &StaffLink) -> Result<()>;
    async fn unlink_staff(&self, calendar_id: &str, staff_id: &str) -> Result<()>;
    async fn list_calendar_staff(&self, calendar_id: &str) -> Result<Vec<CalendarStaff>>;

    // services
    async fn list_services(&self, calendar_id: &str) -> Result<Vec<Service>>;
    async fn get_service(&self, service_id: &str) -> Result<Option<Service>>;
    async fn upsert_service(&self, service: &Service) -> Result<()>;
    async fn delete_service(&self, service_id: &str) -> Result<()>;

    // staff time claims
    /// Live claims (booked, or held and not expired) for these staff that overlap `window`,
    /// across every calendar.
    async fn staff_claims(
        &self,
        staff_ids: &[String],
        window: Interval,
        now: DateTime<Utc>,
    ) -> Result<Vec<Claim>>;
    /// Hold every requested interval or none. Expired holds never block.
    async fn claim(
        &self,
        reqs: &[ClaimRequest],
        now: DateTime<Utc>,
        hold_until: DateTime<Utc>,
    ) -> Result<ClaimResult>;
    /// Turn held claims into booked ones. `slot` -> CoreSwift booking id.
    async fn confirm_claims(&self, hold_ref: Uuid, bookings: &[(u32, String)]) -> Result<()>;
    async fn release_hold(&self, hold_ref: Uuid) -> Result<()>;
    /// Free the booked claims of one booking (cancel).
    async fn release_booking(&self, booking_id: &str) -> Result<()>;
    /// Replace a booking's booked claims with new ones, atomically (reschedule). On conflict the
    /// old claims stay as they were.
    async fn move_booking_claims(
        &self,
        booking_id: &str,
        reqs: &[ClaimRequest],
        now: DateTime<Utc>,
    ) -> Result<ClaimResult>;

    // round robin bookkeeping
    async fn rr_last_assigned(&self, calendar_id: &str) -> Result<HashMap<String, DateTime<Utc>>>;
    async fn rr_touch(&self, calendar_id: &str, staff_id: &str, at: DateTime<Utc>) -> Result<()>;

    // booking records
    async fn put_booking(&self, rec: &BookingRecord) -> Result<()>;
    async fn get_booking(&self, booking_id: &str) -> Result<Option<BookingRecord>>;
    async fn bookings_for_calendar(
        &self,
        calendar_id: &str,
        window: Interval,
    ) -> Result<Vec<BookingRecord>>;
    async fn bookings_for_staff(
        &self,
        staff_id: &str,
        window: Interval,
    ) -> Result<Vec<BookingRecord>>;

    // series
    async fn put_series(&self, s: &Series) -> Result<()>;
    async fn get_series(&self, id: Uuid) -> Result<Option<Series>>;

    // dispatch
    async fn put_unassigned(&self, r: &UnassignedRequest) -> Result<()>;
    async fn get_unassigned(&self, id: Uuid) -> Result<Option<UnassignedRequest>>;
    async fn list_unassigned(
        &self,
        calendar_id: &str,
        open_only: bool,
    ) -> Result<Vec<UnassignedRequest>>;

    // idempotency: a retried request with the same key gets the first answer back
    async fn get_idempotent(&self, tenant_id: &str, key: &str)
    -> Result<Option<serde_json::Value>>;
    async fn put_idempotent(
        &self,
        tenant_id: &str,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<()>;

    // API keys
    async fn put_api_key(&self, k: &ApiKey) -> Result<()>;
    async fn api_key_by_hash(&self, hash: &str) -> Result<Option<ApiKey>>;
    async fn list_api_keys(&self, tenant_id: &str) -> Result<Vec<ApiKey>>;
    async fn get_api_key(&self, id: Uuid) -> Result<Option<ApiKey>>;
    async fn touch_api_key(&self, id: Uuid, at: DateTime<Utc>) -> Result<()>;

    // webhooks
    async fn put_webhook(&self, w: &WebhookEndpoint) -> Result<()>;
    async fn get_webhook(&self, id: Uuid) -> Result<Option<WebhookEndpoint>>;
    async fn list_webhooks(&self, tenant_id: &str) -> Result<Vec<WebhookEndpoint>>;
    async fn delete_webhook(&self, id: Uuid) -> Result<()>;
    async fn put_delivery(&self, d: &WebhookDelivery) -> Result<()>;
    async fn get_delivery(&self, id: Uuid) -> Result<Option<WebhookDelivery>>;
    /// Pending deliveries due now. Implementations should lease them (push next_attempt_at out a
    /// couple of minutes) so two workers never send the same one at once.
    async fn take_due_deliveries(
        &self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<WebhookDelivery>>;
    async fn list_deliveries(&self, endpoint_id: Uuid, limit: u32) -> Result<Vec<WebhookDelivery>>;

    // iCal feeds
    async fn put_feed(&self, f: &FeedToken) -> Result<()>;
    async fn feed_by_hash(&self, hash: &str) -> Result<Option<FeedToken>>;
    async fn list_feeds(&self, tenant_id: &str) -> Result<Vec<FeedToken>>;
    async fn get_feed(&self, id: Uuid) -> Result<Option<FeedToken>>;
}
