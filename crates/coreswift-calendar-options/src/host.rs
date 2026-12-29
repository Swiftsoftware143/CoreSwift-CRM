//! What CoreSwift provides. The developer bot implements `CoreSwiftHost` once, against CoreSwift's
//! existing calendar, booking, slot, contact and automation code. Nothing here replaces those:
//! the booking row is still written by CoreSwift, and its existing checks (including the
//! no-oversell rule on slots) still run.

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::model::{BookingRecord, CalendarKind, Customer, CustomerLocation, StaffMember};
use crate::time::{Interval, WeeklyHours};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostCalendar {
    pub id: String,
    pub tenant_id: String,
    pub name: String,
    pub kind: CalendarKind,
    pub tz: Tz,
    /// Appointment calendars: the calendar's weekly hours.
    pub weekly_hours: WeeklyHours,
    /// Appointment calendars: default booking length.
    pub default_duration_minutes: u32,
    /// Appointment calendars: price per booking (0 = free).
    pub price_cents: i64,
    /// Date-range calendars: price per day.
    pub per_day_price_cents: i64,
    pub min_notice_minutes: u32,
    /// Booking window: how far ahead people can book.
    pub max_days_ahead: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostSlot {
    pub id: String,
    pub calendar_id: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub price_cents: i64,
    pub capacity: u32,
    pub remaining: u32,
    pub label: Option<String>,
}

/// What the add-on asks CoreSwift to write.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostBookingRequest {
    pub calendar_id: String,
    pub kind: CalendarKind,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub slot_id: Option<String>,
    /// Seats taken on an inventory slot. CoreSwift must take these atomically (see INSTALL.md).
    pub seats: u32,
    pub attendees: Vec<String>,
    pub staff_ids: Vec<String>,
    pub service_id: Option<String>,
    pub service_name: Option<String>,
    /// The add-on's quote. CoreSwift may recompute; its figure wins.
    pub price_cents: i64,
    pub customer: Customer,
    pub contact_id: Option<String>,
    pub location: Option<CustomerLocation>,
    pub series_id: Option<uuid::Uuid>,
    pub notes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostBooking {
    pub id: String,
    pub price_cents: i64,
}

/// New time for an existing booking.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostReschedule {
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub slot_id: Option<String>,
    pub staff_ids: Vec<String>,
    pub price_cents: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookingEvent {
    Created,
    Rescheduled,
    Cancelled,
}

/// Who the request is from, as CoreSwift's own sign-in middleware decided. CoreSwift inserts
/// this into the request (`axum::Extension<AuthContext>`) before the owner routes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthContext {
    pub tenant_id: String,
    pub user_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Owner settings, staff, services, keys, webhooks, dispatch.
    Manage,
    /// Customer booking widget with no sign-in.
    PublicBook,
}

#[async_trait]
pub trait CoreSwiftHost: Send + Sync + 'static {
    async fn calendar(&self, calendar_id: &str) -> Result<Option<HostCalendar>>;
    async fn list_calendars(&self, tenant_id: &str) -> Result<Vec<HostCalendar>>;

    /// Busy times already on this calendar (CoreSwift's own bookings and blocks), used when the
    /// calendar has no staff linked, and for date-range calendars with no staff.
    async fn calendar_busy(&self, calendar_id: &str, window: Interval) -> Result<Vec<Interval>>;

    /// Extra busy time for one staff member (their own CoreSwift user calendar, a synced Google
    /// calendar, time off). Bookings made through this add-on are already counted.
    async fn staff_external_busy(
        &self,
        _staff: &StaffMember,
        _window: Interval,
    ) -> Result<Vec<Interval>> {
        Ok(vec![])
    }

    async fn list_slots(&self, calendar_id: &str, window: Interval) -> Result<Vec<HostSlot>>;
    async fn slot(&self, slot_id: &str) -> Result<Option<HostSlot>>;

    /// Match or create the CRM contact for this customer and return its id.
    async fn upsert_contact(
        &self,
        tenant_id: &str,
        customer: &Customer,
        location: Option<&CustomerLocation>,
    ) -> Result<Option<String>>;

    /// Write the booking through CoreSwift's existing booking code. Must keep CoreSwift's existing
    /// checks, and for inventory slots take `seats` atomically or fail (no oversell).
    async fn create_booking(&self, req: &HostBookingRequest) -> Result<HostBooking>;
    async fn reschedule_booking(&self, booking_id: &str, new: &HostReschedule) -> Result<()>;
    async fn cancel_booking(&self, booking_id: &str) -> Result<()>;

    /// Called after a booking is created, moved or cancelled through the add-on. CoreSwift runs
    /// its own automations here, under its own existing on/off switches. The add-on itself sends
    /// nothing to customers.
    async fn on_booking_event(&self, _event: BookingEvent, _booking: &BookingRecord) -> Result<()> {
        Ok(())
    }

    /// Turn an address or zip into coordinates for radius service areas. Optional.
    async fn geocode(&self, _loc: &CustomerLocation) -> Result<Option<(f64, f64)>> {
        Ok(None)
    }

    /// Allow or refuse. For `Manage`, check that `ctx` is signed in and owns the calendar.
    /// For `PublicBook`, check the calendar is published. `calendar_id` is None for
    /// account-wide routes (API keys, webhooks, feeds).
    async fn authorize(
        &self,
        ctx: Option<&AuthContext>,
        calendar_id: Option<&str>,
        access: Access,
    ) -> Result<()>;

    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}
