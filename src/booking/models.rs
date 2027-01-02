use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::FromRow;
use std::collections::HashMap;
use uuid::Uuid;

/// Inserted into request extensions by the host app's auth middleware (admin routes only).
#[derive(Debug, Clone, Copy)]
pub struct TenantId(pub Uuid);

/// To add a calendar type: add a variant here, in the migration CHECK, and one arm in
/// `service::resolve_item`, `service::check_capacity` and `service::availability`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarKind {
    /// Calendly-style: times generated from weekly availability rules.
    Appointment,
    /// Fixed, individually priced slots (newsletter ad placements).
    Inventory,
    /// Multi-day bookings priced per day (directory features, rentals).
    DateRange,
    /// A PROJECT that spans N open days (`settings.project.days`). Closed days are skipped, so a
    /// three-day job starting Friday continues Monday when weekends are closed. Priced per day.
    MultiDay,
    /// A SERVICE CALL: a time is offered only when a crew with the right skill is free, including
    /// travel time (`settings.service_call`); an overlap is refused naming the job in the way.
    ServiceCall,
}

impl CalendarKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Appointment => "appointment",
            Self::Inventory => "inventory",
            Self::DateRange => "date_range",
            Self::MultiDay => "multi_day",
            Self::ServiceCall => "service_call",
        }
    }
}

impl TryFrom<String> for CalendarKind {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        match s.as_str() {
            "appointment" => Ok(Self::Appointment),
            "inventory" => Ok(Self::Inventory),
            "date_range" => Ok(Self::DateRange),
            "multi_day" => Ok(Self::MultiDay),
            "service_call" => Ok(Self::ServiceCall),
            other => Err(format!("unknown calendar kind: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Calendar {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub slug: String,
    #[sqlx(try_from = "String")]
    pub kind: CalendarKind,
    pub timezone: String,
    pub currency: String,
    pub hold_minutes: i32,
    pub settings: Value,
    pub is_active: bool,
    #[serde(default)]
    pub reply_to_email: Option<String>,
    #[serde(default)]
    pub send_confirmation: bool,
    /// "before" = pay to secure the booking; "after" = pay on the confirmation. NULL follows the kind.
    #[serde(default)]
    pub payment_mode: Option<String>,
    /// The calendar's default checkout code/link; a position can override it.
    #[serde(default)]
    pub payment_embed: Option<String>,
    /// The CRM tag applied to the contact this calendar's bookings create, e.g. "Palm Bay - Sponsor".
    /// Null/empty means this calendar does not tag. One field, ten calendars, no code branch per city.
    #[serde(default)]
    pub sponsor_tag: Option<String>,
    /// The key a payment provider must present when reporting a completed sale.
    ///
    /// NEVER serialised into a calendar payload (2026-12-05). It is a bearer credential: whoever
    /// holds it can POST `/api/public/booking/payments/<provider>` and mark an order PAID. It has
    /// its own door — `GET /api/booking/calendars/:id/payment-wiring` hands it to the owner so it
    /// can be pasted into the payment provider, and `.../rotate` replaces it. Until this attribute
    /// the key rode along in the LIST and DETAIL responses, so every signed-in workspace member
    /// received it merely by opening the calendar screen; no screen ever read it from there
    /// (measured: 0 references in the console's calendar module).
    #[serde(default, skip_serializing)]
    pub payment_webhook_key: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Resource {
    pub id: Uuid,
    pub calendar_id: Uuid,
    pub name: String,
    pub description: String,
    pub capacity: i32,
    pub price_cents: i64,
    /// The "was" price, shown struck through beside `price_cents` and NEVER charged.
    pub compare_at_price_cents: Option<i64>,
    pub duration_min: i32,
    /// When true, a booking here closes every other position on that date — and any other position
    /// booked on a date closes this one for that date.
    pub exclusive: bool,
    /// Artwork spec for this position, e.g. "600x150". None means the mail states no size.
    pub size: Option<String>,
    /// This product's own checkout code/link; None means "use the calendar's".
    pub checkout_embed: Option<String>,
    /// "before" | "after"; None means "use the calendar's".
    pub payment_mode: Option<String>,
    pub slot_interval_min: i32,
    pub buffer_min: i32,
    pub min_notice_min: i32,
    pub sort_order: i32,
    pub metadata: Value,
    pub active: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct AvailabilityRule {
    /// 0 = Monday .. 6 = Sunday
    pub weekday: i16,
    pub start_time: NaiveTime,
    pub end_time: NaiveTime,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Slot {
    pub id: Uuid,
    pub resource_id: Uuid,
    /// Set when the slot was closed by an exclusivity rule rather than by hand.
    pub closed_reason: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub capacity: i32,
    pub price_cents: i64,
    pub label: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Bundle {
    pub id: Uuid,
    pub calendar_id: Uuid,
    pub name: String,
    /// "percent_off" | "fixed_price"
    pub kind: String,
    pub min_items: i32,
    pub percent_off: i32,
    pub fixed_price_cents: i64,
    pub eligible_resource_ids: Vec<Uuid>,
    pub required_resource_ids: Vec<Uuid>,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Order {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub calendar_id: Uuid,
    pub contact_id: Option<Uuid>,
    pub customer_name: String,
    pub customer_email: String,
    pub status: String,
    pub subtotal_cents: i64,
    pub discount_cents: i64,
    pub total_cents: i64,
    pub bundle_id: Option<Uuid>,
    pub hold_expires_at: DateTime<Utc>,
    pub payment_ref: Option<String>,
    pub notes: String,
    pub created_at: DateTime<Utc>,
    /// unpaid | paid | refunded. INTERNAL state: the sponsor is told "booked", never "purchased".
    #[serde(default)]
    pub payment_status: String,
    #[serde(default)]
    pub paid_at: Option<DateTime<Utc>>,
    /// The provider's own transaction id, when it sent one.
    #[serde(default)]
    pub payment_reference: Option<String>,
    /// The tracking link that produced this booking — attribution, never shown to a sponsor.
    #[serde(default)]
    pub tracking_url: Option<String>,
    #[serde(default)]
    pub payment_provider: Option<String>,
    /// CARD 19 — the random code the after-booking page receives. Never a name, email or amount,
    /// and never the manage credential (which is the customer's own key to reschedule/cancel).
    #[serde(default)]
    pub public_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Booking {
    pub id: Uuid,
    pub order_id: Uuid,
    pub resource_id: Uuid,
    /// The booked position's own name, joined in on reads (`booking_resources.name`) so the console
    /// can say WHAT was booked, not just when. Null on write paths that RETURN a booking row without
    /// the join — additive, never a rename, so older consoles keep working.
    #[serde(default)]
    #[sqlx(default)]
    pub resource_name: Option<String>,
    pub slot_id: Option<Uuid>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub quantity: i32,
    pub price_cents: i64,
    pub status: String,
    pub hold_expires_at: DateTime<Utc>,
    pub meta: Value,
    /// How this booking arrived: booking_page | missed_call | manual | external_api | unknown.
    /// Written by the door that took it, so attribution reads one column instead of guessing.
    #[serde(default)]
    #[sqlx(default)]
    pub source: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct OrderWithBookings {
    #[serde(flatten)]
    pub order: Order,
    pub bookings: Vec<Booking>,
    /// CARD 19 — REPEAT PICKUPS. Present only when the caller asked to repeat the booking: how many
    /// extra collections were asked for, how many were placed, and the days that could not be
    /// (full, or no slot on that day). A repeat that silently booked fewer times than asked would be
    /// a promise the calendar did not keep.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat: Option<serde_json::Value>,
}

/// One bookable opening returned by the availability endpoint (all calendar kinds).
#[derive(Debug, Clone, Serialize)]
pub struct Opening {
    pub resource_id: Uuid,
    pub resource_name: String,
    /// Set for inventory calendars; pass it back as `slot_id` when ordering.
    pub slot_id: Option<Uuid>,
    pub label: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub price_cents: i64,
    /// Carried so the booking page can strike a "was" price through without asking a second endpoint.
    /// Only ever set when it is GREATER than `price_cents`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare_at_price_cents: Option<i64>,
    pub remaining: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Quote {
    pub subtotal_cents: i64,
    pub discount_cents: i64,
    pub total_cents: i64,
    pub bundle_id: Option<Uuid>,
    pub bundle_name: Option<String>,
}

// ---------- request payloads ----------

#[derive(Debug, Deserialize)]
pub struct NewCalendar {
    pub name: String,
    pub slug: String,
    pub kind: CalendarKind,
    pub timezone: Option<String>,
    pub currency: Option<String>,
    pub hold_minutes: Option<i32>,
    pub settings: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct NewResource {
    pub name: String,
    pub description: Option<String>,
    pub capacity: Option<i32>,
    pub price_cents: Option<i64>,
    /// Display-only "was" price. Optional at the door: an owner who does not sell on a founders rate
    /// never sees or sends it.
    #[serde(default)]
    pub compare_at_price_cents: Option<i64>,
    /// Blocks every other position on a date this one is booked, in both directions.
    #[serde(default)]
    pub exclusive: Option<bool>,
    /// The artwork spec, e.g. "600x150". Stated in the confirmation email.
    #[serde(default)]
    pub size: Option<String>,
    /// This product's OWN checkout code or link. Empty falls back to the calendar's.
    #[serde(default)]
    pub checkout_embed: Option<String>,
    /// This product's payment timing: "before" or "after". Empty falls back to the calendar's.
    #[serde(default)]
    pub payment_mode: Option<String>,
    pub duration_min: Option<i32>,
    pub slot_interval_min: Option<i32>,
    pub buffer_min: Option<i32>,
    pub min_notice_min: Option<i32>,
    pub sort_order: Option<i32>,
    pub metadata: Option<Value>,
}

/// Bulk-create inventory slots, e.g. every Tue/Thu issue for a quarter.
#[derive(Debug, Deserialize)]
pub struct GenerateSlots {
    pub from: NaiveDate,
    /// inclusive
    pub to: NaiveDate,
    /// 0 = Monday .. 6 = Sunday
    pub weekdays: Vec<u32>,
    /// Local send/publish time in the calendar timezone.
    pub time: NaiveTime,
    pub duration_min: Option<i32>,
    pub capacity: Option<i32>,
    /// Defaults to the resource price.
    pub price_cents: Option<i64>,
    /// Per-weekday override, e.g. {"1": 15000} makes Tuesdays $150.
    #[serde(default)]
    pub weekday_prices: HashMap<u32, i64>,
    pub label: Option<String>,
}

/// Generate dated slots for SEVERAL positions of one calendar in a single run.
///
/// Measured 2026-11-23: the console's generator had no position selector at all — it always took the
/// first position — so on every calendar only ONE of four products could ever be given dates. This
/// request carries the window plus the positions to fill, so one run can fill all of them.
#[derive(Debug, Deserialize)]
pub struct GenerateForCalendar {
    #[serde(flatten)]
    pub window: GenerateSlots,
    /// Position ids. Empty means every position on the calendar.
    #[serde(default)]
    pub resource_ids: Vec<Uuid>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSlot {
    pub price_cents: Option<i64>,
    pub capacity: Option<i32>,
    pub label: Option<String>,
    /// "open" | "closed"
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct NewBundle {
    pub name: String,
    pub kind: String,
    pub min_items: i32,
    pub percent_off: Option<i32>,
    pub fixed_price_cents: Option<i64>,
    #[serde(default)]
    pub eligible_resource_ids: Vec<Uuid>,
    #[serde(default)]
    pub required_resource_ids: Vec<Uuid>,
}

/// What to send depends on the calendar kind:
///   inventory   -> slot_id
///   appointment -> starts_at
///   date_range  -> start_date + end_date (end exclusive)
#[derive(Debug, Clone, Deserialize)]
pub struct OrderItemInput {
    pub resource_id: Uuid,
    pub slot_id: Option<Uuid>,
    pub starts_at: Option<DateTime<Utc>>,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub quantity: Option<i32>,
    pub meta: Option<Value>,
}

/// One extra question on the booking form, with whether its answer is required.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct FormField {
    pub id: Uuid,
    pub calendar_id: Uuid,
    pub key: String,
    pub label: String,
    pub kind: String,
    pub required: bool,
    pub placeholder: Option<String>,
    pub help: Option<String>,
    pub sort_order: i32,
    pub is_active: bool,
}

#[derive(Debug, Deserialize)]
pub struct NewFormField {
    pub key: Option<String>,
    pub label: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub required: Option<bool>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub help: Option<String>,
    #[serde(default)]
    pub sort_order: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct QuoteRequest {
    pub items: Vec<OrderItemInput>,
}

/// The CoreSwift account a booking is linked to when the visitor was signed in (or created a free
/// account) on the public booking page (kanban t_dc73741d, migration 398). `None` on the guest path.
#[derive(Debug, Clone, Copy)]
pub struct Booker {
    pub user_id: Uuid,
    pub tenant_id: Uuid,
}

#[derive(Debug, Deserialize)]
pub struct NewOrder {
    pub customer_name: String,
    pub customer_email: String,
    pub contact_id: Option<Uuid>,
    /// The buyer's company, as the booking form captured it. Optional: a booking must never depend on it.
    #[serde(default, alias = "buyerCompany", alias = "company")]
    pub company: Option<String>,
    pub notes: Option<String>,
    /// Optional, because a booking must never depend on a phone number.
    #[serde(default)]
    pub phone: Option<String>,
    /// What the buyer ticked, stored with the order. Absent means NO consent: `Option` -> false.
    #[serde(default)]
    pub sms_opt_in: Option<bool>,
    /// The tracking link (or short code) that produced this booking. Attribution only.
    #[serde(default)]
    pub tracking_url: Option<String>,
    /// Answers to the calendar's own questions (`booking_form_fields`), keyed by field key. Validated
    /// server-side against which fields are required — a form rule enforced only in the browser is a
    /// suggestion, and an order missing a mandatory answer is refused by name.
    #[serde(default)]
    pub answers: Option<serde_json::Value>,
    // CARD 19 — PICKUPS AND DELIVERIES. A collection calendar asks for the two addresses as ZIP
    // codes before it shows times, and refuses one it does not serve. Optional at the door so every
    // existing caller (and every appointments/inventory calendar) is untouched.
    #[serde(default)]
    pub pickup_zip: Option<String>,
    #[serde(default)]
    pub dropoff_zip: Option<String>,
    /// CARD 19 — REPEAT PICKUPS: book the same collection again every day or every week, `repeat_count`
    /// extra times. Offered on a calendar with dated slots (settings.pickup), refused elsewhere.
    #[serde(default)]
    pub repeat_every: Option<String>,
    #[serde(default)]
    pub repeat_count: Option<u32>,
    pub items: Vec<OrderItemInput>,
}

#[derive(Debug, Deserialize)]
pub struct ManualPayment {
    /// What the operator saw on the transfer, the cheque, the cash slip. Optional, never invented.
    #[serde(default)]
    pub reference: Option<String>,
    /// WHO the money was from, when the booking itself names nobody (kanban t_939b2e68). The console
    /// asks for it in the same step; the door refuses a paid sale that names nobody rather than
    /// recording money against an empty string and dropping it out of every lifetime figure.
    #[serde(default)]
    pub contact_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
pub struct ConfirmOrder {
    pub payment_ref: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RangeQuery {
    pub from: NaiveDate,
    /// inclusive
    pub to: NaiveDate,
    /// `?w=<workspace>` — only needed when the same calendar name exists in more than one workspace
    #[serde(default)]
    pub w: Option<String>,
}

/// Everything an owner may change about a calendar after it exists. Every field is optional: a
/// missing one means "leave it as it is".
#[derive(Debug, Deserialize)]
pub struct UpdateCalendar {
    pub name: Option<String>,
    /// When the buyer pays: "before" or "after". Empty string clears it back to the kind's default.
    #[serde(default)]
    pub payment_mode: Option<String>,
    /// The provider's embed code or checkout link, pasted in.
    #[serde(default)]
    pub payment_embed: Option<String>,
    /// The web address (`/b/<slug>`). Optional; when present it replaces the current one.
    #[serde(default)]
    pub slug: Option<String>,
    pub settings: Option<Value>,
    pub reply_to_email: Option<String>,
    pub send_confirmation: Option<bool>,
    /// Empty string CLEARS it; a name sets it. Absent leaves it alone.
    #[serde(default)]
    pub sponsor_tag: Option<String>,
}

/// The notification set as the console sends it: whole lists, replaced together.
#[derive(Debug, Deserialize)]
pub struct NotifySettingsInput {
    #[serde(default)]
    pub notify_emails: Option<Vec<NotifyEmailIn>>,
    #[serde(default)]
    pub reminders: Option<Vec<ReminderIn>>,
    #[serde(default)]
    pub tag_rules: Option<Vec<TagRuleIn>>,
    /// Which LIST each stage adds the booker to (or takes them out of). Independent of the tag rules:
    /// an owner may use one, the other, or both.
    #[serde(default)]
    pub list_rules: Option<Vec<ListRuleIn>>,
}

/// One list rule from the console: the list, the stage it runs on, and whether it adds or removes.
#[derive(Debug, Deserialize)]
pub struct ListRuleIn {
    pub list_id: String,
    pub stage: String,
    #[serde(default)]
    pub mode: String,
}

#[derive(Debug, Deserialize)]
pub struct NotifyEmailIn {
    pub email: String,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ReminderIn {
    pub offset_minutes: i32,
    #[serde(default)]
    pub audience: String,
}

#[derive(Debug, Deserialize)]
pub struct TagRuleIn {
    pub tag_name: String,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub mode: String,
}
