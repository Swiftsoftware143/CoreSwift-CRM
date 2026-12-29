//! Data types. Everything serializes to the JSON the API speaks and the Postgres store keeps.

use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::time::{Interval, WeeklyHours};

/// CoreSwift's three calendar types. These are unchanged: every option below sits on top of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarKind {
    /// Calendly-style: open times come from weekly hours. Booking needs `starts_at`.
    Appointment,
    /// Ad slots / capacity slots: published slots with price and capacity. Booking needs `slot_id`.
    #[serde(alias = "ad_slots", alias = "capacity")]
    Inventory,
    /// Booked by start and end date. Booking needs `start_date` and `end_date`.
    DateRange,
}

// ---------------------------------------------------------------------------------------------
// Feature switches (global). All ON by default, per David's rule: features ship switched on.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeatureSwitches {
    pub round_robin: bool,
    pub collective: bool,
    pub recurring: bool,
    pub service_menu: bool,
    pub group_seats: bool,
    pub territory_routing: bool,
    pub unassigned_fallback: bool,
    pub api_keys: bool,
    pub public_api: bool,
    pub webhooks: bool,
    /// Sends queued webhook events to the URLs account owners added themselves.
    pub webhook_delivery: bool,
    pub ical_feeds: bool,
    /// MCP server at /mcp for agents (uses the same API keys and scopes).
    pub mcp: bool,
}

impl Default for FeatureSwitches {
    fn default() -> Self {
        FeatureSwitches {
            round_robin: true,
            collective: true,
            recurring: true,
            service_menu: true,
            group_seats: true,
            territory_routing: true,
            unassigned_fallback: true,
            api_keys: true,
            public_api: true,
            webhooks: true,
            webhook_delivery: true,
            ical_feeds: true,
            mcp: true,
        }
    }
}

impl FeatureSwitches {
    /// Everything on, except any switch set to off/false/0 in the environment, e.g.
    /// `CALENDAR_FEATURE_WEBHOOK_DELIVERY=off`.
    pub fn from_env() -> Self {
        let mut f = FeatureSwitches::default();
        let off = |name: &str| {
            std::env::var(format!("CALENDAR_FEATURE_{name}"))
                .map(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "off" | "false" | "0" | "no"
                    )
                })
                .unwrap_or(false)
        };
        f.round_robin &= !off("ROUND_ROBIN");
        f.collective &= !off("COLLECTIVE");
        f.recurring &= !off("RECURRING");
        f.service_menu &= !off("SERVICE_MENU");
        f.group_seats &= !off("GROUP_SEATS");
        f.territory_routing &= !off("TERRITORY_ROUTING");
        f.unassigned_fallback &= !off("UNASSIGNED_FALLBACK");
        f.api_keys &= !off("API_KEYS");
        f.public_api &= !off("PUBLIC_API");
        f.webhooks &= !off("WEBHOOKS");
        f.webhook_delivery &= !off("WEBHOOK_DELIVERY");
        f.ical_feeds &= !off("ICAL_FEEDS");
        f.mcp &= !off("MCP");
        f
    }
}

// ---------------------------------------------------------------------------------------------
// Per-calendar options
// ---------------------------------------------------------------------------------------------

/// Who gets the booking when a calendar has staff (or subcontractors) linked to it.
/// With no staff linked, every mode behaves exactly like today's calendar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Assignment {
    /// Ignore staff; the calendar behaves as it does today.
    Off,
    /// Bookings rotate across staff, or go to whoever is free, by the chosen strategy.
    RoundRobin {
        #[serde(default)]
        strategy: RrStrategy,
    },
    /// A time is only offered when every required person is free (e.g. owner plus a tech).
    Collective {
        /// Empty = every staff member linked to the calendar is required.
        #[serde(default)]
        required_staff_ids: Vec<String>,
    },
}

impl Default for Assignment {
    fn default() -> Self {
        Assignment::RoundRobin {
            strategy: RrStrategy::Rotate,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RrStrategy {
    /// Whoever was assigned longest ago goes next (even rotation).
    #[default]
    Rotate,
    /// Whoever has the fewest bookings in the surrounding two weeks goes next.
    LeastBooked,
    /// Lowest priority number first ("first available" in a set order), rotation breaks ties.
    Priority,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrequencyKind {
    /// Every N weeks on the same weekday and time.
    Weekly,
    /// Every N months on the same date (the 31st becomes the month's last day).
    MonthlyDate,
    /// Every N months on the same weekday position, e.g. 2nd Tuesday (a 5th becomes the last).
    MonthlyWeekday,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeriesPolicy {
    /// Book every visit or none of them.
    #[default]
    AllOrNothing,
    /// Book the visits that are free and list the ones that weren't.
    SkipConflicts,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecurringOptions {
    /// Customers may book a repeating visit on this calendar (appointment calendars only).
    pub allowed: bool,
    pub frequencies: Vec<FrequencyKind>,
    pub max_occurrences: u32,
    /// Largest "every N" allowed (weeks for weekly, months for monthly).
    pub max_interval: u32,
    pub policy: SeriesPolicy,
    /// Try to give every visit to the same staff member (same pool tech every week).
    pub keep_same_staff: bool,
    /// Keep adding visits past the end of the series by itself. That would act on its own, so
    /// it stays OFF, and this crate has no background job that does it.
    pub auto_extend: bool,
}

impl Default for RecurringOptions {
    fn default() -> Self {
        RecurringOptions {
            allowed: true,
            frequencies: vec![
                FrequencyKind::Weekly,
                FrequencyKind::MonthlyDate,
                FrequencyKind::MonthlyWeekday,
            ],
            max_occurrences: 12,
            max_interval: 4,
            policy: SeriesPolicy::AllOrNothing,
            keep_same_staff: true,
            auto_extend: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeatOptions {
    /// Seats one booking may take on an inventory (capacity) slot, e.g. a family of 4 in a class.
    pub min_per_booking: u32,
    pub max_per_booking: u32,
    /// Ask for one name per seat.
    pub collect_attendee_names: bool,
}

impl Default for SeatOptions {
    fn default() -> Self {
        SeatOptions {
            min_per_booking: 1,
            max_per_booking: 10,
            collect_attendee_names: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerritoryOptions {
    /// Route by the customer's address once any linked staff member has a service area.
    pub routing: bool,
    /// When nobody covers the address, still take the request for manual dispatch.
    pub fallback_no_coverage: bool,
    /// When people cover the address but nobody is free, take the request for manual dispatch
    /// instead of refusing.
    pub fallback_when_full: bool,
}

impl Default for TerritoryOptions {
    fn default() -> Self {
        TerritoryOptions {
            routing: true,
            fallback_no_coverage: true,
            fallback_when_full: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarOptions {
    pub calendar_id: String,
    pub assignment: Assignment,
    /// Let the customer choose a staff member from the eligible ones.
    pub customer_can_pick_staff: bool,
    /// Use the calendar's services (each with its own length and price) once any exist.
    pub service_menu: bool,
    /// When services exist, a booking must name one.
    pub require_service_choice: bool,
    pub recurring: RecurringOptions,
    pub seats: SeatOptions,
    pub territory: TerritoryOptions,
    /// Minutes between offered start times. None = the booking's own length (today's behavior).
    pub slot_step_minutes: Option<u32>,
    /// How long a staff member is held while CoreSwift writes the booking.
    pub hold_minutes: u32,
    /// Date-range days counted inclusive (Jan 1 to Jan 3 = 3 days). False counts nights.
    pub range_end_inclusive: bool,
    pub updated_at: Option<DateTime<Utc>>,
}

impl Default for CalendarOptions {
    fn default() -> Self {
        CalendarOptions {
            calendar_id: String::new(),
            assignment: Assignment::default(),
            customer_can_pick_staff: false,
            service_menu: true,
            require_service_choice: true,
            recurring: RecurringOptions::default(),
            seats: SeatOptions::default(),
            territory: TerritoryOptions::default(),
            slot_step_minutes: None,
            hold_minutes: 10,
            range_end_inclusive: true,
            updated_at: None,
        }
    }
}

impl CalendarOptions {
    pub fn defaults_for(calendar_id: &str) -> Self {
        CalendarOptions {
            calendar_id: calendar_id.to_string(),
            ..Default::default()
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Staff / subcontractors and service areas
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CountyRef {
    pub state: String,
    pub county: String,
}

/// Where a staff member or subcontractor works. A staff member covers an address when any one
/// of their areas matches it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServiceArea {
    Nationwide,
    /// "33101", or a prefix like "331*".
    Zips {
        zips: Vec<String>,
    },
    /// Miles from a point (their home or shop). Needs the customer's coordinates, which come
    /// from the request or from `CoreSwiftHost::geocode`.
    Radius {
        lat: f64,
        lon: f64,
        miles: f64,
    },
    /// Two-letter state codes, e.g. ["FL", "GA"].
    States {
        states: Vec<String>,
    },
    Counties {
        counties: Vec<CountyRef>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomerLocation {
    pub address: Option<String>,
    pub zip: Option<String>,
    pub state: Option<String>,
    pub county: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
}

impl CustomerLocation {
    pub fn is_empty(&self) -> bool {
        self.address.is_none()
            && self.zip.is_none()
            && self.state.is_none()
            && self.county.is_none()
            && (self.lat.is_none() || self.lon.is_none())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StaffMember {
    pub id: String,
    pub tenant_id: String,
    pub name: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    /// Their own time zone. None = the calendar's.
    #[serde(default)]
    pub tz: Option<Tz>,
    /// Their own weekly hours (in their time zone). None = the calendar's hours.
    #[serde(default)]
    pub weekly_hours: Option<WeeklyHours>,
    #[serde(default)]
    pub service_areas: Vec<ServiceArea>,
    /// CoreSwift user id, if this staff member also logs in to CoreSwift.
    #[serde(default)]
    pub external_ref: Option<String>,
    #[serde(default = "yes")]
    pub active: bool,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
}

pub(crate) fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffLink {
    pub calendar_id: String,
    pub staff_id: String,
    /// Lower goes first with the "priority" strategy.
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default = "yes")]
    pub active: bool,
}

fn default_priority() -> i32 {
    100
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalendarStaff {
    pub staff: StaffMember,
    pub link: StaffLink,
}

/// What a customer sees about a staff member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffPublic {
    pub id: String,
    pub name: String,
}

// ---------------------------------------------------------------------------------------------
// Service menu
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Service {
    pub id: String,
    pub calendar_id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Appointment calendars: this service's length. None = the calendar's default length.
    #[serde(default)]
    pub duration_minutes: Option<u32>,
    /// Appointment calendars: this service's price. None = the calendar's price.
    #[serde(default)]
    pub price_cents: Option<i64>,
    /// Date-range calendars: price per day for this service. None = the calendar's.
    #[serde(default)]
    pub per_day_price_cents: Option<i64>,
    #[serde(default)]
    pub buffer_before_minutes: u32,
    #[serde(default)]
    pub buffer_after_minutes: u32,
    /// Staff who can do this service. Empty = everyone on the calendar.
    #[serde(default)]
    pub staff_ids: Vec<String>,
    #[serde(default = "yes")]
    pub active: bool,
    #[serde(default)]
    pub sort_order: i32,
}

// ---------------------------------------------------------------------------------------------
// Bookings, series, dispatch requests
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Customer {
    pub name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recurrence {
    pub frequency: FrequencyKind,
    /// Every N weeks (weekly) or months (monthly). Default 1.
    #[serde(default = "one")]
    pub every: u32,
    #[serde(default)]
    pub count: Option<u32>,
    #[serde(default)]
    pub until: Option<NaiveDate>,
}

fn one() -> u32 {
    1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookingStatus {
    Booked,
    Cancelled,
}

/// The add-on's record of a booking made through it. The booking row itself still lives in
/// CoreSwift's own table; `id` is CoreSwift's booking id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BookingRecord {
    pub id: String,
    pub tenant_id: String,
    pub calendar_id: String,
    pub kind: CalendarKind,
    pub status: BookingStatus,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub slot_id: Option<String>,
    pub seats: u32,
    #[serde(default)]
    pub attendees: Vec<String>,
    pub staff_ids: Vec<String>,
    pub service_id: Option<String>,
    pub contact_id: Option<String>,
    pub series_id: Option<Uuid>,
    pub customer: Customer,
    pub location: Option<CustomerLocation>,
    pub price_cents: i64,
    /// "widget", "owner", "dispatch" or "api:<key id>".
    pub source: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeriesStatus {
    Active,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub id: Uuid,
    pub tenant_id: String,
    pub calendar_id: String,
    pub recurrence: Recurrence,
    pub status: SeriesStatus,
    pub booking_ids: Vec<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnassignedReason {
    /// Nobody's service area covers the address.
    NoCoverage,
    /// People cover it, but nobody was free at that time.
    AllBusy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnassignedStatus {
    Open,
    Assigned,
    Closed,
}

/// A request kept for manual dispatch. Nothing is sent to anyone when one is made, apart from
/// the account owner's own webhooks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnassignedRequest {
    pub id: Uuid,
    pub tenant_id: String,
    pub calendar_id: String,
    pub reason: UnassignedReason,
    pub starts_at: Option<DateTime<Utc>>,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub service_id: Option<String>,
    pub customer: Customer,
    pub location: Option<CustomerLocation>,
    pub notes: Option<String>,
    pub status: UnassignedStatus,
    pub booking_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------------------------
// Staff time claims (double-booking protection)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    /// Held while CoreSwift writes the booking; frees itself when `expires_at` passes.
    Held,
    Booked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub id: Uuid,
    pub hold_ref: Uuid,
    /// Position inside a multi-claim request (series visit number).
    pub slot: u32,
    pub staff_id: String,
    pub calendar_id: String,
    pub interval: Interval,
    pub status: ClaimStatus,
    pub expires_at: Option<DateTime<Utc>>,
    pub booking_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimRequest {
    pub staff_id: String,
    pub calendar_id: String,
    pub interval: Interval,
    pub slot: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimResult {
    Held(Uuid),
    Conflict { staff_id: String },
}

// ---------------------------------------------------------------------------------------------
// Connect-your-own-app: API keys, webhooks, calendar feeds
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// List calendars, read availability and bookings.
    Read,
    /// Create, reschedule and cancel bookings.
    Book,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKey {
    pub id: Uuid,
    pub tenant_id: String,
    pub name: String,
    /// First characters of the key, safe to show ("cswk_3f9a1c").
    pub prefix: String,
    /// SHA-256 of the full key. The key itself is shown once and never stored.
    #[serde(skip_serializing)]
    pub hash: String,
    pub scopes: Vec<Scope>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

pub const WEBHOOK_EVENTS: &[&str] = &[
    "booking.created",
    "booking.rescheduled",
    "booking.cancelled",
    "dispatch.request_created",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookEndpoint {
    pub id: Uuid,
    pub tenant_id: String,
    pub url: String,
    /// Signing secret ("whsec_..."). Shown once at creation; needed in storage to sign.
    #[serde(skip_serializing)]
    pub secret: String,
    pub events: Vec<String>,
    pub active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Pending,
    Delivered,
    /// Gave up after the last retry, or the endpoint was removed.
    Dead,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebhookDelivery {
    pub id: Uuid,
    pub endpoint_id: Uuid,
    pub tenant_id: String,
    pub event_id: Uuid,
    pub event_type: String,
    pub payload: Value,
    pub status: DeliveryStatus,
    pub attempts: u32,
    pub next_attempt_at: DateTime<Utc>,
    pub last_status: Option<u16>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub delivered_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FeedTarget {
    Calendar { calendar_id: String },
    Staff { staff_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedToken {
    pub id: Uuid,
    pub tenant_id: String,
    pub target: FeedTarget,
    #[serde(skip_serializing)]
    pub token_hash: String,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// Who is acting. Owners may force a staff member and skip routing; customers and API keys follow
/// the calendar's options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor {
    Owner,
    Customer,
    ApiKey { key_id: Uuid },
    Dispatch,
}

impl Actor {
    pub fn source(&self) -> String {
        match self {
            Actor::Owner => "owner".into(),
            Actor::Customer => "widget".into(),
            Actor::ApiKey { key_id } => format!("api:{key_id}"),
            Actor::Dispatch => "dispatch".into(),
        }
    }
    pub fn is_owner(&self) -> bool {
        matches!(self, Actor::Owner | Actor::Dispatch)
    }
}
