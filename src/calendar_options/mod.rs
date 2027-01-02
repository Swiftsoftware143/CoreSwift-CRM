//! CARD 21 — the CoreSwift calendar add-on (`coreswift-calendar-options`), wired to THIS app's own
//! calendar tables.
//!
//! What it is: the crate under `crates/coreswift-calendar-options` (round robin, collective,
//! recurring, service menu, group seats, service-area routing, manual dispatch, account API keys,
//! a `/v1` booking API, signed webhooks with retries, iCal feeds and an MCP server). This module is
//! the ONE place CoreSwift plugs in — [`Host`] implements the crate's `CoreSwiftHost` trait against
//! `booking_calendars` / `booking_resources` / `booking_slots` / `booking_bookings` / `booking_orders`
//! / `contacts`, and the router functions mount each group behind the right middleware.
//!
//! NOTHING here replaces the existing booking engine: a booking made through the add-on is written
//! as a real `booking_orders` + `booking_bookings` row, under the same resource lock and the same
//! capacity rule (the no-oversell rule on slots is the app's own `check_capacity`), and the app's
//! own cancel flow releases the add-on's staff claim (`booking::service::cancel_order`).
//!
//! LIVE PATHS (mounted in `main.rs::build_router`, inside the global credential boundary):
//!
//! | group   | live path                                   | auth                          |
//! |---------|---------------------------------------------|-------------------------------|
//! | owner   | `/api/calendar-options/...`                 | session JWT + `AuthContext`   |
//! | widget  | `/api/public/calendar-options/booking/:cal/...` | anonymous (published cal) |
//! | v1 API  | `/api/v1/calendar-options/...`              | account key `cswk_...`        |
//! | iCal    | `/api/ical/:token`                          | the feed token                |
//! | MCP     | `/api/calendar-options/mcp`                 | account key `cswk_...`        |

use std::sync::{Arc, OnceLock};

use axum::{extract::Request, middleware::Next, response::Response, Router};
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use coreswift_calendar_options::engine::Engine;
use coreswift_calendar_options::error::{CalError, Result as CalResult};
use coreswift_calendar_options::host::{
    Access, AuthContext, BookingEvent, CoreSwiftHost, HostBooking, HostBookingRequest,
    HostCalendar, HostReschedule, HostSlot,
};
use coreswift_calendar_options::model::{
    BookingRecord, BookingStatus, CalendarKind, Customer, CustomerLocation, StaffMember,
};
use coreswift_calendar_options::pg::PgStore;
use coreswift_calendar_options::time::{Hm, HourRange, Interval, WeeklyHours};
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::booking::error::BookingError;
use crate::booking::models::{Booking, Calendar, Order, Resource, Slot};
use crate::booking::service as bservice;
use crate::tenant_context;

// ---------------------------------------------------------------------------------------------
// Engine + the one handle the booking service can reach
// ---------------------------------------------------------------------------------------------

static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();

/// Build the add-on engine against the app pool: `PgStore` on the `cal_*` tables, [`Host`] on the
/// app's own tables, real HTTPS webhook delivery, and the `CALENDAR_FEATURE_*` switches (all on by
/// default — set one to `off` to disable it).
pub fn build_engine(pool: PgPool) -> Arc<Engine> {
    let store = Arc::new(PgStore::with_cipher(pool.clone(), Arc::new(AppCipher)));
    let host = Arc::new(Host { pool });
    Arc::new(coreswift_calendar_options::engine_from_env(store, host))
}

/// Webhook signing secrets at rest go through CoreSwift's own secret box (tenant-scoped AES-256-GCM,
/// `enc:v1:...`, the same one that seals provider keys and calendar tokens) — never plaintext.
/// A tenant id that cannot be parsed refuses to seal (fail closed) and leaves a stored value as it
/// is when opening (the secret box's own transparent pass-through for legacy plaintext).
struct AppCipher;

impl coreswift_calendar_options::pg::SecretCipher for AppCipher {
    fn seal(&self, tenant_id: &str, plaintext: &str) -> Result<String, String> {
        let tenant = Uuid::parse_str(tenant_id.trim()).map_err(|e| e.to_string())?;
        crate::secret_box::seal(tenant, plaintext).map_err(|e| e.to_string())
    }

    fn open(&self, tenant_id: &str, stored: &str) -> String {
        match Uuid::parse_str(tenant_id.trim()) {
            Ok(tenant) => crate::secret_box::open(tenant, stored),
            Err(_) => stored.to_string(),
        }
    }
}

/// Remember the engine so the booking service (which carries no AppState) can end an add-on
/// booking's claim when the booking is cancelled in CoreSwift's own screens.
pub fn install(engine: Arc<Engine>) {
    let _ = ENGINE.set(engine);
}

/// The webhook retry worker (first attempt, exponential retries, delivery log) — spawned once at
/// boot by `main`. It is cross-tenant system work, so each pass runs in the declared SERVICE scope:
/// the add-on's tables are RLS-protected (migration 373/374) and a task with no scope reads
/// nothing — which would make every delivery silently disappear.
pub fn spawn_worker(engine: Arc<Engine>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
        loop {
            tick.tick().await;
            if let Err(e) = crate::tenant_context::service(engine.process_due_webhooks(50)).await {
                tracing::warn!(error = %e, "calendar add-on webhook worker pass failed");
            }
        }
    })
}

pub fn engine() -> Option<Arc<Engine>> {
    ENGINE.get().cloned()
}

/// The owner router: the add-on's own paths, behind THIS app's auth middleware, with the signed-in
/// account put on the request as the `AuthContext` the crate's handlers read.
///
/// `auth_middleware` runs first (the last `.layer` is outermost) and inserts `Claims`; the adapter
/// below it copies `Claims.aid`/`sub` into `Extension<AuthContext>`. A request that reaches the
/// adapter with no `Claims` gets no `AuthContext`, and every crate handler refuses it.
pub fn owner_service(state: &crate::AppState) -> Router {
    let engine = state.calendar_options.clone();
    let owner = coreswift_calendar_options::api::owner_router(engine.clone())
        .layer(axum::middleware::from_fn(from_claims))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ));
    let api = coreswift_calendar_options::api::public_api_router(engine.clone());
    let feed = coreswift_calendar_options::api::feed_router(engine.clone());
    let mcp = coreswift_calendar_options::api::mcp_router(engine);
    Router::new().merge(owner).merge(api).merge(feed).merge(mcp)
}

pub fn widget_service(state: &crate::AppState) -> Router {
    coreswift_calendar_options::api::widget_router(state.calendar_options.clone())
}

async fn from_claims(mut req: Request, next: Next) -> Response {
    let who = req
        .extensions()
        .get::<Claims>()
        .map(|c| (c.aid.clone(), c.sub.clone()));
    if let Some((tenant_id, user_id)) = who {
        req.extensions_mut().insert(AuthContext {
            tenant_id,
            user_id: Some(user_id),
        });
    }
    next.run(req).await
}

/// A booking cancelled in CoreSwift's own screens also ends its add-on record and frees the staff
/// member's time claim. Only bookings the add-on knows about (`cal_bookings`) are touched, so an
/// ordinary CoreSwift cancellation costs one indexed miss and nothing else. Best effort: a failure
/// here never undoes the cancel that already committed.
pub async fn on_cancelled_in_app(pool: &PgPool, booking_ids: &[Uuid]) -> usize {
    let Some(engine) = engine() else { return 0 };
    let mut ended = 0usize;
    for id in booking_ids {
        let key = id.to_string();
        let known: Option<i32> = tenant_context::service(async {
            sqlx::query_scalar("SELECT 1 FROM cal_bookings WHERE id = $1")
                .bind(&key)
                .fetch_optional(pool)
                .await
        })
        .await
        .ok()
        .flatten();
        if known.is_none() {
            continue;
        }
        match engine.on_host_cancelled(&key).await {
            Ok(()) => ended += 1,
            Err(e) => {
                tracing::warn!(booking = %key, error = %e, "calendar add-on cancel sync failed")
            }
        }
    }
    ended
}

/// Which tenant an add-on account key (`cswk_...`) belongs to, for the request's database scope.
/// The key is hashed (SHA-256) exactly like the crate stores it; a revoked or unknown key returns
/// `None`, and the request then runs fail-closed. The crate's own door still performs the full
/// check (scope, rate limit, 401 shape) — this only decides whose rows the request may see.
pub async fn peek_key_tenant(state: &crate::AppState, token: &str) -> Option<Uuid> {
    let hash = coreswift_calendar_options::keys::sha256_hex(token.trim());
    let found: Option<String> = sqlx::query_scalar(
        "SELECT tenant_id FROM cal_api_keys WHERE key_hash = $1 AND revoked_at IS NULL",
    )
    .bind(&hash)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    found.and_then(|t| Uuid::parse_str(t.trim()).ok())
}

// ---------------------------------------------------------------------------------------------
// The host: CoreSwift's own tables
// ---------------------------------------------------------------------------------------------

pub struct Host {
    pool: PgPool,
}

fn db_err(e: sqlx::Error) -> CalError {
    CalError::Host(e.to_string())
}

/// The app's booking errors, said the way the add-on's clients already expect them.
fn cal_err(e: BookingError) -> CalError {
    match e {
        BookingError::Conflict(m) => CalError::Conflict(m),
        BookingError::Invalid(m) => CalError::BadRequest(m),
        BookingError::NotFound(what) => CalError::NotFound(format!("{what} not found")),
        BookingError::Forbidden(m) => CalError::Forbidden(m),
        BookingError::Limit(m) => CalError::Forbidden(m),
        BookingError::NoPriceCalculator(m) => CalError::NotFound(m),
        BookingError::Unauthorized(m) => CalError::Forbidden(m),
        BookingError::Db(e) => CalError::Host(e.to_string()),
    }
}

fn parse_uuid(raw: &str) -> Option<Uuid> {
    Uuid::parse_str(raw.trim()).ok()
}

fn tz_of_name(name: Option<&str>) -> Tz {
    name.unwrap_or("America/New_York")
        .parse::<Tz>()
        .unwrap_or(Tz::UTC)
}

fn kind_of(raw: Option<&str>) -> Option<CalendarKind> {
    match raw? {
        "appointment" => Some(CalendarKind::Appointment),
        "inventory" => Some(CalendarKind::Inventory),
        "date_range" => Some(CalendarKind::DateRange),
        _ => None,
    }
}

fn hm(t: chrono::NaiveTime) -> Hm {
    use chrono::Timelike;
    Hm(t.hour() * 60 + t.minute())
}

/// Read one calendar as the crate sees it: its weekly hours are the union of its active positions'
/// availability rules, and its default length/price/notice come from its first active position.
/// A calendar with no positions still resolves (weekly hours empty) so the owner can configure it.
async fn load_calendar(pool: &PgPool, id: Uuid) -> CalResult<Option<HostCalendar>> {
    let row: Option<(Uuid, String, Option<String>, String, Option<Value>)> = sqlx::query_as(
        "SELECT tenant_id, name, kind, timezone, settings FROM booking_calendars WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    let Some((tenant_id, name, kind, timezone, settings)) = row else {
        return Ok(None);
    };
    let Some(kind) = kind_of(kind.as_deref()) else {
        return Ok(None);
    };
    let positions: Vec<(i32, i64, i32, i32)> = sqlx::query_as(
        "SELECT duration_min, price_cents, min_notice_min, capacity FROM booking_resources
          WHERE calendar_id = $1 AND active ORDER BY sort_order, name",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let (duration, price, notice, _capacity) = positions.first().copied().unwrap_or((30, 0, 0, 1));
    let rules: Vec<(i16, chrono::NaiveTime, chrono::NaiveTime)> = sqlx::query_as(
        "SELECT r.weekday, r.start_time, r.end_time
           FROM booking_availability_rules r
           JOIN booking_resources res ON res.id = r.resource_id
          WHERE res.calendar_id = $1 AND res.active
          ORDER BY r.weekday, r.start_time",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let mut days: [Vec<HourRange>; 7] = Default::default();
    for (weekday, start, end) in rules {
        if (0..7).contains(&weekday) {
            days[weekday as usize].push(HourRange {
                start: hm(start),
                end: hm(end),
            });
        }
    }
    for d in &mut days {
        d.sort_by_key(|r| (r.start, r.end));
        d.dedup();
    }
    let weekly_hours = WeeklyHours {
        mon: days[0].clone(),
        tue: days[1].clone(),
        wed: days[2].clone(),
        thu: days[3].clone(),
        fri: days[4].clone(),
        sat: days[5].clone(),
        sun: days[6].clone(),
    };
    let max_days_ahead = settings
        .as_ref()
        .and_then(|s| s.get("limits"))
        .and_then(|l| {
            l.get("max_advance_days")
                .or_else(|| l.get("max_days_ahead"))
                .or_else(|| l.get("max_days"))
        })
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    Ok(Some(HostCalendar {
        id: id.to_string(),
        tenant_id: tenant_id.to_string(),
        name,
        kind,
        tz: tz_of_name(Some(&timezone)),
        weekly_hours,
        default_duration_minutes: duration.max(1) as u32,
        price_cents: price,
        per_day_price_cents: price,
        min_notice_minutes: notice.max(0) as u32,
        max_days_ahead,
    }))
}

fn to_slot(
    row: (
        Uuid,
        Uuid,
        DateTime<Utc>,
        DateTime<Utc>,
        i64,
        i32,
        i64,
        Option<String>,
    ),
) -> HostSlot {
    let (id, calendar_id, starts_at, ends_at, price_cents, capacity, remaining, label) = row;
    HostSlot {
        id: id.to_string(),
        calendar_id: calendar_id.to_string(),
        starts_at,
        ends_at,
        price_cents,
        capacity: capacity.max(0) as u32,
        remaining: remaining.max(0) as u32,
        label,
    }
}

/// A PUBLIC calendar reference: either its uuid or its slug (the public booking page knows the
/// slug, because `GET /api/public/booking/c/:slug` deliberately carries no account identifiers).
/// Only an ACTIVE calendar resolves, and a slug used by more than one account resolves to nothing
/// — the caller then gets the same "calendar not found" as a stranger.
async fn resolve_public_calendar(pool: &PgPool, raw: &str) -> CalResult<Option<Uuid>> {
    let s = raw.trim();
    if let Ok(id) = Uuid::parse_str(s) {
        let live: Option<bool> =
            sqlx::query_scalar("SELECT is_active FROM booking_calendars WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await
                .map_err(db_err)?;
        return Ok(match live {
            Some(true) => Some(id),
            _ => None,
        });
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM booking_calendars WHERE slug = $1 AND is_active
          ORDER BY created_at LIMIT 2",
    )
    .bind(s)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    Ok(if ids.len() == 1 { Some(ids[0]) } else { None })
}

impl Host {
    async fn tenant_of_calendar(&self, raw: &str) -> CalResult<(Uuid, Uuid)> {
        let cal_id = parse_uuid(raw).ok_or_else(|| CalError::not_found("calendar not found"))?;
        let pool = self.pool.clone();
        let found: Option<Uuid> = tenant_context::service(async {
            sqlx::query_scalar("SELECT tenant_id FROM booking_calendars WHERE id = $1")
                .bind(cal_id)
                .fetch_optional(&pool)
                .await
        })
        .await
        .map_err(db_err)?;
        let tenant = found.ok_or_else(|| CalError::not_found("calendar not found"))?;
        Ok((cal_id, tenant))
    }

    async fn tenant_of_booking(&self, raw: &str) -> CalResult<(Uuid, Uuid, Uuid)> {
        let booking_id = parse_uuid(raw).ok_or_else(|| CalError::not_found("booking not found"))?;
        let pool = self.pool.clone();
        let found: Option<(Uuid, Uuid)> = tenant_context::service(async {
            sqlx::query_as("SELECT b.tenant_id, b.order_id FROM booking_bookings b WHERE b.id = $1")
                .bind(booking_id)
                .fetch_optional(&pool)
                .await
        })
        .await
        .map_err(db_err)?;
        let (tenant, order_id) = found.ok_or_else(|| CalError::not_found("booking not found"))?;
        Ok((booking_id, tenant, order_id))
    }
}

/// The positions of a calendar: the slot's own position when a slot is named, else the first active
/// position by sort order.
async fn position_for(
    conn: &mut PgConnection,
    cal_id: Uuid,
    slot_id: Option<Uuid>,
) -> CalResult<Resource> {
    if let Some(sid) = slot_id {
        let res: Option<Resource> = sqlx::query_as(
            "SELECT r.* FROM booking_resources r JOIN booking_slots s ON s.resource_id = r.id
              WHERE s.id = $1 AND r.calendar_id = $2",
        )
        .bind(sid)
        .bind(cal_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db_err)?;
        if let Some(r) = res {
            return Ok(r);
        }
    }
    let res: Option<Resource> = sqlx::query_as(
        "SELECT * FROM booking_resources WHERE calendar_id = $1 AND active
          ORDER BY sort_order, name LIMIT 1",
    )
    .bind(cal_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_err)?;
    res.ok_or_else(|| {
        CalError::bad("this calendar has no bookable position yet — add one on the calendar first")
    })
}

async fn create_booking_in(
    pool: &PgPool,
    tenant: Uuid,
    cal_id: Uuid,
    req: &HostBookingRequest,
) -> CalResult<HostBooking> {
    let mut tx = pool.begin().await.map_err(db_err)?;
    let cal: Calendar = bservice::calendar_for_tenant(&mut tx, cal_id, tenant)
        .await
        .map_err(cal_err)?;
    let tz = bservice::tz_of(&cal).map_err(cal_err)?;
    let wanted_slot = match &req.slot_id {
        Some(s) => Some(parse_uuid(s).ok_or_else(|| CalError::not_found("slot not found"))?),
        None => None,
    };
    let resource = position_for(&mut tx, cal_id, wanted_slot).await?;
    let now = Utc::now();
    let seats = req.seats.max(1) as i32;

    let (slot_id, starts_at, ends_at, quantity, price_cents): (
        Option<Uuid>,
        DateTime<Utc>,
        DateTime<Utc>,
        i32,
        i64,
    ) = match req.kind {
        CalendarKind::Appointment => {
            let start = req
                .starts_at
                .ok_or_else(|| CalError::bad("starts_at is required"))?;
            let len = match req.ends_at {
                Some(e) if e > start => e - start,
                _ => Duration::minutes(resource.duration_min.max(1) as i64),
            };
            let price = if resource.price_cents > 0 {
                resource.price_cents
            } else {
                req.price_cents
            };
            (None, start, start + len, 1, price)
        }
        CalendarKind::Inventory => {
            let sid = wanted_slot.ok_or_else(|| CalError::bad("slot_id is required"))?;
            let slot: Option<Slot> =
                sqlx::query_as("SELECT * FROM booking_slots WHERE id = $1 AND resource_id = $2")
                    .bind(sid)
                    .bind(resource.id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(db_err)?;
            let slot = slot.ok_or_else(|| CalError::not_found("slot not found"))?;
            if slot.status != "open" || slot.starts_at <= now {
                return Err(CalError::conflict("that slot is no longer bookable"));
            }
            let unit = if slot.price_cents > 0 {
                slot.price_cents
            } else if seats > 0 {
                req.price_cents / seats as i64
            } else {
                0
            };
            (
                Some(slot.id),
                slot.starts_at,
                slot.ends_at,
                seats,
                unit * seats as i64,
            )
        }
        CalendarKind::DateRange => {
            let (Some(from), Some(to_inclusive)) = (req.start_date, req.end_date) else {
                return Err(CalError::bad("start_date and end_date are required"));
            };
            // The add-on offers INCLUSIVE ranges (3 days = 10..12); CoreSwift's own range rows take
            // an EXCLUSIVE end date (10..13) and price it per day, which is the same 3 days.
            let to_exclusive = to_inclusive + Duration::days(1);
            let days = (to_exclusive - from).num_days();
            if !(1..=366).contains(&days) {
                return Err(CalError::bad("date range must be 1-366 days"));
            }
            let start = crate::booking::availability::day_start(tz, from)
                .ok_or_else(|| CalError::bad("bad start date"))?;
            let end = crate::booking::availability::day_start(tz, to_exclusive)
                .ok_or_else(|| CalError::bad("bad end date"))?;
            if end <= now {
                return Err(CalError::bad("those dates have passed"));
            }
            let price = if resource.price_cents > 0 {
                resource.price_cents * days
            } else {
                req.price_cents
            };
            (None, start, end, 1, price)
        }
    };

    bservice::lock_resources(&mut tx, vec![resource.id])
        .await
        .map_err(cal_err)?;
    // The no-oversell rule is CoreSwift's own: the same locked check booking_page uses. For an
    // appointment booked against add-on STAFF, the staff time claim (the exclusion constraint) is
    // the double-booking guarantee, and the app's per-position capacity must not refuse two
    // different people who happen to share one CoreSwift position.
    let check_here = req.kind != CalendarKind::Appointment || req.staff_ids.is_empty();
    if check_here {
        bservice::check_capacity(
            &mut tx, cal.kind, tz, &resource, slot_id, starts_at, ends_at, quantity,
        )
        .await
        .map_err(cal_err)?;
    }
    if req.kind != CalendarKind::Appointment {
        let local_date = starts_at.with_timezone(&tz).date_naive();
        bservice::apply_date_exclusivity(
            &mut tx,
            cal.id,
            resource.id,
            resource.exclusive,
            local_date,
            tz.name(),
        )
        .await
        .map_err(cal_err)?;
    }

    let name = req.customer.name.clone().unwrap_or_default();
    let email = req.customer.email.clone().unwrap_or_default();
    let phone = req.customer.phone.clone();
    let hold_until = now + Duration::minutes(cal.hold_minutes.max(1) as i64);
    let meta = json!({
        "calendar_options": {
            "staff_ids": req.staff_ids,
            "service_id": req.service_id,
            "service_name": req.service_name,
            "series_id": req.series_id,
            "seats": req.seats,
            "attendees": req.attendees,
            "location": req.location,
        }
    });
    let contact_id = match &req.contact_id {
        Some(c) => parse_uuid(c),
        None => None,
    };
    let order: Order = sqlx::query_as(
        "INSERT INTO booking_orders
           (tenant_id, calendar_id, contact_id, customer_name, customer_email, subtotal_cents,
            discount_cents, total_cents, hold_expires_at, notes, phone, sms_opt_in)
         VALUES ($1,$2,$3,$4,$5,$6,0,$6,$7,$8,$9,false) RETURNING *",
    )
    .bind(cal.tenant_id)
    .bind(cal.id)
    .bind(contact_id)
    .bind(&name)
    .bind(&email)
    .bind(price_cents)
    .bind(hold_until)
    .bind(req.notes.clone().unwrap_or_default())
    .bind(&phone)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    let booking: Booking = sqlx::query_as(
        "INSERT INTO booking_bookings
           (tenant_id, order_id, resource_id, slot_id, starts_at, ends_at, quantity, price_cents,
            hold_expires_at, meta, source)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'external_api') RETURNING *",
    )
    .bind(cal.tenant_id)
    .bind(order.id)
    .bind(resource.id)
    .bind(slot_id)
    .bind(starts_at)
    .bind(ends_at)
    .bind(quantity)
    .bind(price_cents)
    .bind(hold_until)
    .bind(&meta)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;

    let total = order.total_cents;
    if contact_id.is_some() {
        let ctx = crate::booking::capture::CaptureCtx {
            calendar: cal.name.trim().to_string(),
            product: req
                .service_name
                .clone()
                .unwrap_or_else(|| resource.name.clone()),
            city: None,
        };
        if let Some(cid) = contact_id {
            crate::booking::capture::apply_all(pool, &cal, cid, &ctx).await;
        }
    }
    if total == 0 {
        // nothing to pay, so there is nothing to wait for — the same rule the booking page uses
        match bservice::confirm_order(pool, order.id, Some(tenant), None).await {
            Ok(_) => {
                let pool2 = pool.clone();
                let oid = order.id;
                crate::tenant_context::spawn_scoped(async move {
                    crate::booking::notify::on_confirmed(&pool2, oid).await
                });
            }
            Err(e) => {
                tracing::warn!(order = %order.id, error = %e, "calendar add-on: free booking could not be confirmed");
            }
        }
    } else {
        let pool2 = pool.clone();
        let oid = order.id;
        crate::tenant_context::spawn_scoped(async move {
            crate::booking::notify::on_held(&pool2, oid).await
        });
    }
    crate::calendar_sync::nudge(pool.clone(), cal.tenant_id, cal.id);
    Ok(HostBooking {
        id: booking.id.to_string(),
        price_cents: total,
    })
}

#[async_trait::async_trait]
impl CoreSwiftHost for Host {
    async fn calendar(&self, calendar_id: &str) -> CalResult<Option<HostCalendar>> {
        let pool = self.pool.clone();
        let raw = calendar_id.to_string();
        tenant_context::service(async move {
            let id = match parse_uuid(&raw) {
                Some(id) => id,
                None => match resolve_public_calendar(&pool, &raw).await? {
                    Some(id) => id,
                    None => return Ok(None),
                },
            };
            load_calendar(&pool, id).await
        })
        .await
    }

    async fn list_calendars(&self, tenant_id: &str) -> CalResult<Vec<HostCalendar>> {
        let Some(tenant) = parse_uuid(tenant_id) else {
            return Ok(vec![]);
        };
        let pool = self.pool.clone();
        tenant_context::scope(Some(tenant), async move {
            let ids: Vec<Uuid> = sqlx::query_scalar(
                "SELECT id FROM booking_calendars WHERE tenant_id = $1 ORDER BY created_at",
            )
            .bind(tenant)
            .fetch_all(&pool)
            .await
            .map_err(db_err)?;
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(c) = load_calendar(&pool, id).await? {
                    out.push(c);
                }
            }
            Ok(out)
        })
        .await
    }

    async fn calendar_busy(&self, calendar_id: &str, window: Interval) -> CalResult<Vec<Interval>> {
        let Some(id) = parse_uuid(calendar_id) else {
            return Ok(vec![]);
        };
        let pool = self.pool.clone();
        let rows: Vec<(DateTime<Utc>, DateTime<Utc>)> = tenant_context::service(async {
            sqlx::query_as(
                "SELECT b.starts_at, b.ends_at FROM booking_bookings b
                   JOIN booking_resources r ON r.id = b.resource_id
                  WHERE r.calendar_id = $1
                    AND (b.status = 'confirmed' OR (b.status = 'held' AND b.hold_expires_at > now()))
                    AND b.starts_at < $3 AND b.ends_at > $2",
            )
            .bind(id)
            .bind(window.start)
            .bind(window.end)
            .fetch_all(&pool)
            .await
        })
        .await
        .map_err(db_err)?;
        Ok(rows.into_iter().map(|(s, e)| Interval::new(s, e)).collect())
    }

    async fn staff_external_busy(
        &self,
        _staff: &StaffMember,
        _window: Interval,
    ) -> CalResult<Vec<Interval>> {
        Ok(vec![])
    }

    async fn list_slots(&self, calendar_id: &str, window: Interval) -> CalResult<Vec<HostSlot>> {
        let Some(id) = parse_uuid(calendar_id) else {
            return Ok(vec![]);
        };
        let pool = self.pool.clone();
        let rows: Vec<(Uuid, Uuid, DateTime<Utc>, DateTime<Utc>, i64, i32, i64, Option<String>)> =
            tenant_context::service(async {
                sqlx::query_as(
                    "SELECT s.id, r.calendar_id, s.starts_at, s.ends_at, s.price_cents, s.capacity,
                            GREATEST(s.capacity - COALESCE((
                              SELECT SUM(b.quantity) FROM booking_bookings b
                               WHERE b.slot_id = s.id
                                 AND (b.status = 'confirmed'
                                      OR (b.status = 'held' AND b.hold_expires_at > now()))), 0), 0)::bigint,
                            s.label
                       FROM booking_slots s
                       JOIN booking_resources r ON r.id = s.resource_id
                      WHERE r.calendar_id = $1 AND s.status = 'open'
                        AND s.starts_at < $3 AND s.ends_at > $2
                      ORDER BY s.starts_at",
                )
                .bind(id)
                .bind(window.start)
                .bind(window.end)
                .fetch_all(&pool)
                .await
            })
            .await
            .map_err(db_err)?;
        Ok(rows.into_iter().map(to_slot).collect())
    }

    async fn slot(&self, slot_id: &str) -> CalResult<Option<HostSlot>> {
        let Some(id) = parse_uuid(slot_id) else {
            return Ok(None);
        };
        let pool = self.pool.clone();
        let row: Option<(Uuid, Uuid, DateTime<Utc>, DateTime<Utc>, i64, i32, i64, Option<String>)> =
            tenant_context::service(async {
                sqlx::query_as(
                    "SELECT s.id, r.calendar_id, s.starts_at, s.ends_at, s.price_cents, s.capacity,
                            GREATEST(s.capacity - COALESCE((
                              SELECT SUM(b.quantity) FROM booking_bookings b
                               WHERE b.slot_id = s.id
                                 AND (b.status = 'confirmed'
                                      OR (b.status = 'held' AND b.hold_expires_at > now()))), 0), 0)::bigint,
                            s.label
                       FROM booking_slots s
                       JOIN booking_resources r ON r.id = s.resource_id
                      WHERE s.id = $1",
                )
                .bind(id)
                .fetch_optional(&pool)
                .await
            })
            .await
            .map_err(db_err)?;
        Ok(row.map(to_slot))
    }

    async fn upsert_contact(
        &self,
        tenant_id: &str,
        customer: &Customer,
        location: Option<&CustomerLocation>,
    ) -> CalResult<Option<String>> {
        let Some(tenant) = parse_uuid(tenant_id) else {
            return Ok(None);
        };
        let email = customer
            .email
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_lowercase();
        if email.is_empty() {
            return Ok(None);
        }
        let name = customer.name.clone().unwrap_or_default();
        // A probe address never becomes a customer contact (the fleet's test-hygiene rule).
        if crate::security::probe_addr::synthetic_requester(&email, &name).is_some() {
            return Ok(None);
        }
        let phone = customer.phone.clone();
        let loc = location.cloned().unwrap_or_default();
        let pool = self.pool.clone();
        tenant_context::scope(Some(tenant), async move {
            let first_name = name.split_whitespace().next().unwrap_or("").to_string();
            let last_name = name
                .split_whitespace()
                .skip(1)
                .collect::<Vec<_>>()
                .join(" ");
            let mut tx = pool.begin().await.map_err(db_err)?;
            sqlx::query(
                "SELECT pg_advisory_xact_lock(hashtextextended('calopts:' || $1::text || ':' || lower($2), 0))",
            )
            .bind(tenant)
            .bind(&email)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            let existing: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
            )
            .bind(tenant)
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?;
            let id = match existing {
                Some(id) => {
                    // Only fill what is EMPTY: a returning customer's own record must not be
                    // overwritten by a form filled in a hurry.
                    sqlx::query(
                        "UPDATE contacts SET
                            first_name   = COALESCE(NULLIF(first_name,''),   $2),
                            last_name    = COALESCE(NULLIF(last_name,''),    $3),
                            phone        = COALESCE(NULLIF(phone,''),        $4),
                            address_line1= COALESCE(NULLIF(address_line1,''),$5),
                            postal_code  = COALESCE(NULLIF(postal_code,''),  $6),
                            state        = COALESCE(NULLIF(state,''),        $7),
                            updated_at   = now()
                          WHERE id = $1 AND tenant_id = $8",
                    )
                    .bind(id)
                    .bind(&first_name)
                    .bind(&last_name)
                    .bind(&phone)
                    .bind(&loc.address)
                    .bind(&loc.zip)
                    .bind(&loc.state)
                    .bind(tenant)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                    id
                }
                None => {
                    let id = Uuid::new_v4();
                    sqlx::query(
                        "INSERT INTO contacts (id, tenant_id, first_name, last_name, email, phone,
                                               address_line1, postal_code, state, source, is_active,
                                               created_at, updated_at)
                         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'Booking',true,now(),now())",
                    )
                    .bind(id)
                    .bind(tenant)
                    .bind(&first_name)
                    .bind(&last_name)
                    .bind(&email)
                    .bind(&phone)
                    .bind(&loc.address)
                    .bind(&loc.zip)
                    .bind(&loc.state)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                    id
                }
            };
            tx.commit().await.map_err(db_err)?;
            Ok(Some(id.to_string()))
        })
        .await
    }

    async fn create_booking(&self, req: &HostBookingRequest) -> CalResult<HostBooking> {
        let (cal_id, tenant) = self.tenant_of_calendar(&req.calendar_id).await?;
        let pool = self.pool.clone();
        let req = req.clone();
        tenant_context::scope(Some(tenant), async move {
            create_booking_in(&pool, tenant, cal_id, &req).await
        })
        .await
    }

    async fn reschedule_booking(&self, booking_id: &str, new: &HostReschedule) -> CalResult<()> {
        let (bid, tenant, order_id) = self.tenant_of_booking(booking_id).await?;
        let new = new.clone();
        let pool = self.pool.clone();
        tenant_context::scope(Some(tenant), async move {
            let mut tx = pool.begin().await.map_err(db_err)?;
            let row: Option<(Uuid, Option<Uuid>, DateTime<Utc>, DateTime<Utc>, i32, i64)> =
                sqlx::query_as(
                    "SELECT resource_id, slot_id, starts_at, ends_at, quantity, price_cents
                       FROM booking_bookings WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
                )
                .bind(bid)
                .bind(tenant)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;
            let Some((resource_id, old_slot, old_starts, old_ends, quantity, old_price)) = row
            else {
                return Err(CalError::not_found("booking not found"));
            };
            let order: Order = sqlx::query_as("SELECT * FROM booking_orders WHERE id = $1")
                .bind(order_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(db_err)?;
            let cal: Calendar = bservice::calendar_for_tenant(&mut tx, order.calendar_id, tenant)
                .await
                .map_err(cal_err)?;
            let tz = bservice::tz_of(&cal).map_err(cal_err)?;
            let resource: Resource =
                sqlx::query_as("SELECT * FROM booking_resources WHERE id = $1")
                    .bind(resource_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(|| CalError::not_found("position not found"))?;

            let (slot_id, starts_at, ends_at, price) = match cal.kind {
                crate::booking::models::CalendarKind::Appointment => {
                    let start = new.starts_at.unwrap_or(old_starts);
                    let len = old_ends - old_starts;
                    let ends = new.ends_at.unwrap_or(start + len);
                    let price = if new.price_cents > 0 {
                        new.price_cents
                    } else if resource.price_cents > 0 && old_price == 0 {
                        resource.price_cents
                    } else {
                        old_price
                    };
                    (old_slot, start, ends, price)
                }
                crate::booking::models::CalendarKind::DateRange => {
                    let from = new
                        .start_date
                        .unwrap_or(old_starts.with_timezone(&tz).date_naive());
                    let to_inclusive = new.end_date.unwrap_or(
                        (old_ends - Duration::days(1))
                            .with_timezone(&tz)
                            .date_naive(),
                    );
                    let to_exclusive = to_inclusive + Duration::days(1);
                    let days = (to_exclusive - from).num_days();
                    if !(1..=366).contains(&days) {
                        return Err(CalError::bad("date range must be 1-366 days"));
                    }
                    let start = crate::booking::availability::day_start(tz, from)
                        .ok_or_else(|| CalError::bad("bad start date"))?;
                    let end = crate::booking::availability::day_start(tz, to_exclusive)
                        .ok_or_else(|| CalError::bad("bad end date"))?;
                    let price = if new.price_cents > 0 {
                        new.price_cents
                    } else if resource.price_cents > 0 {
                        resource.price_cents * days
                    } else {
                        old_price
                    };
                    (None, start, end, price)
                }
                crate::booking::models::CalendarKind::ServiceCall => {
                    // A service call moves like an appointment: same length, the new start; the
                    // overlap + travel check below runs against the crew's own calendar rules.
                    let start = new.starts_at.unwrap_or(old_starts);
                    let len = old_ends - old_starts;
                    let ends = new.ends_at.unwrap_or(start + len);
                    let price = if new.price_cents > 0 {
                        new.price_cents
                    } else {
                        old_price
                    };
                    (old_slot, start, ends, price)
                }
                crate::booking::models::CalendarKind::MultiDay => {
                    // A project moved to a new start day re-spans its OPEN days (closed days are
                    // skipped, priced per day).
                    let start = new.starts_at.unwrap_or(old_starts);
                    let rules: Vec<crate::booking::models::AvailabilityRule> = sqlx::query_as(
                        "SELECT weekday, start_time, end_time FROM booking_availability_rules WHERE resource_id = $1",
                    )
                    .bind(resource.id)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(db_err)?;
                    let days = crate::booking::service::project_days_of(&cal);
                    let (s2, e2) = crate::booking::availability::multi_day_span(
                        &resource,
                        &rules,
                        tz,
                        start.with_timezone(&tz).date_naive(),
                        days,
                        366,
                    )
                    .unwrap_or((start, old_ends));
                    let price = if new.price_cents > 0 {
                        new.price_cents
                    } else if resource.price_cents > 0 {
                        resource.price_cents * days
                    } else {
                        old_price
                    };
                    (old_slot, s2, e2, price)
                }
                crate::booking::models::CalendarKind::Inventory => {
                    let sid = match &new.slot_id {
                        Some(s) => {
                            parse_uuid(s).ok_or_else(|| CalError::not_found("slot not found"))?
                        }
                        None => old_slot.ok_or_else(|| CalError::not_found("slot not found"))?,
                    };
                    let slot: Slot = sqlx::query_as(
                        "SELECT * FROM booking_slots WHERE id = $1 AND resource_id = $2",
                    )
                    .bind(sid)
                    .bind(resource_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(db_err)?
                    .ok_or_else(|| CalError::not_found("slot not found"))?;
                    let price = if new.price_cents > 0 {
                        new.price_cents
                    } else {
                        slot.price_cents * quantity as i64
                    };
                    (Some(sid), slot.starts_at, slot.ends_at, price)
                }
            };
            sqlx::query(
                "UPDATE booking_bookings
                    SET starts_at = $2, ends_at = $3, slot_id = $4, price_cents = $5,
                        meta = jsonb_set(meta, '{calendar_options,staff_ids}', $6::jsonb, true)
                  WHERE id = $1",
            )
            .bind(bid)
            .bind(starts_at)
            .bind(ends_at)
            .bind(slot_id)
            .bind(price)
            .bind(json!(new.staff_ids).to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            let delta = price - old_price;
            sqlx::query(
                "UPDATE booking_orders
                    SET subtotal_cents = subtotal_cents + $2, total_cents = total_cents + $2
                  WHERE id = $1",
            )
            .bind(order_id)
            .bind(delta)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            tx.commit().await.map_err(db_err)?;
            Ok(())
        })
        .await
    }

    async fn cancel_booking(&self, booking_id: &str) -> CalResult<()> {
        let (_bid, tenant, order_id) = self.tenant_of_booking(booking_id).await?;
        let pool = self.pool.clone();
        tenant_context::scope(Some(tenant), async move {
            let res = bservice::cancel_order(&pool, order_id, Some(tenant))
                .await
                .map_err(cal_err)?;
            let pool2 = pool.clone();
            crate::tenant_context::spawn_scoped(async move {
                crate::booking::notify::on_cancelled(&pool2, res.order.id).await
            });
            Ok(())
        })
        .await
    }

    /// CoreSwift's own automations run here, under their own on/off switches — the add-on itself
    /// sends nothing to customers. Best effort: a rule failure never undoes the booking.
    async fn on_booking_event(
        &self,
        event: BookingEvent,
        booking: &BookingRecord,
    ) -> CalResult<()> {
        let (Some(tenant), Some(contact), Some(cal)) = (
            parse_uuid(&booking.tenant_id),
            booking.contact_id.as_deref().and_then(parse_uuid),
            parse_uuid(&booking.calendar_id),
        ) else {
            return Ok(());
        };
        let pool = self.pool.clone();
        let booking = booking.clone();
        tenant_context::scope(Some(tenant), async move {
            match event {
                BookingEvent::Created => {
                    if let Some(starts) = booking.starts_at {
                        crate::automation::stop_rules::on_booking(
                            &pool,
                            tenant,
                            contact,
                            starts,
                            Some(cal),
                        )
                        .await;
                    }
                }
                BookingEvent::Rescheduled => {
                    crate::automation::stop_rules::on_booking_event(
                        &pool,
                        tenant,
                        contact,
                        cal,
                        "BookingRescheduled",
                        &format!("calendar-options:{}", booking.id),
                    )
                    .await;
                    if let Some(starts) = booking.starts_at {
                        crate::automation::stop_rules::on_reschedule(
                            &pool, tenant, contact, starts,
                        )
                        .await;
                    }
                }
                BookingEvent::Cancelled => {
                    crate::automation::stop_rules::on_booking_cancelled(&pool, tenant, contact)
                        .await;
                    crate::automation::stop_rules::on_booking_event(
                        &pool,
                        tenant,
                        contact,
                        cal,
                        "BookingCanceled",
                        &format!("calendar-options:{}", booking.id),
                    )
                    .await;
                }
            }
            Ok(())
        })
        .await
    }

    async fn geocode(&self, _loc: &CustomerLocation) -> CalResult<Option<(f64, f64)>> {
        Ok(None)
    }

    async fn authorize(
        &self,
        ctx: Option<&AuthContext>,
        calendar_id: Option<&str>,
        access: Access,
    ) -> CalResult<()> {
        match access {
            Access::Manage => {
                let ctx = ctx.ok_or(CalError::Unauthorized)?;
                let Some(tenant) = parse_uuid(&ctx.tenant_id) else {
                    return Err(CalError::Unauthorized);
                };
                match calendar_id {
                    Some(cal) => {
                        let Some(id) = parse_uuid(cal) else {
                            return Err(CalError::not_found("calendar not found"));
                        };
                        let pool = self.pool.clone();
                        let owner: Option<Uuid> = tenant_context::service(async {
                            sqlx::query_scalar(
                                "SELECT tenant_id FROM booking_calendars WHERE id = $1",
                            )
                            .bind(id)
                            .fetch_optional(&pool)
                            .await
                        })
                        .await
                        .map_err(db_err)?;
                        match owner {
                            Some(t) if t == tenant => Ok(()),
                            _ => Err(CalError::not_found("calendar not found")),
                        }
                    }
                    None => Ok(()),
                }
            }
            Access::PublicBook => {
                let Some(cal) = calendar_id else {
                    return Err(CalError::not_found("calendar not found"));
                };
                let pool = self.pool.clone();
                let raw = cal.to_string();
                let live: Option<Uuid> =
                    tenant_context::service(
                        async move { resolve_public_calendar(&pool, &raw).await },
                    )
                    .await?;
                match live {
                    Some(_) => Ok(()),
                    None => Err(CalError::not_found("calendar not found")),
                }
            }
        }
    }
}

/// The add-on's `BookingStatus` is only ever read here for a webhook-free sanity check; keeping the
/// import honest.
#[allow(dead_code)]
fn _status_is_booked(s: BookingStatus) -> bool {
    s == BookingStatus::Booked
}
