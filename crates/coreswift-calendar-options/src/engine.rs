//! The booking engine: availability and booking with the five options on top of CoreSwift's
//! three calendar types, plus service-area routing, manual dispatch, reschedule and cancel.
//!
//! Double-booking protection: a staff member's time is claimed in the store (all-or-nothing)
//! before CoreSwift writes the booking, and released if CoreSwift refuses. Slots keep CoreSwift's
//! own no-oversell check: seats are passed through and CoreSwift takes them atomically.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::error::{CalError, Result};
use crate::host::*;
use crate::keys::RateLimiter;
use crate::model::*;
use crate::recurring::occurrences;
use crate::store::OptionsStore;
use crate::territory;
use crate::time::*;
use crate::webhooks::WebhookTransport;

pub struct Engine {
    pub store: Arc<dyn OptionsStore>,
    pub host: Arc<dyn CoreSwiftHost>,
    pub features: FeatureSwitches,
    pub transport: Arc<dyn WebhookTransport>,
    pub limiter: RateLimiter,
    in_flight: Mutex<HashSet<(String, String)>>,
    /// Makes round-robin stamps strictly increase, so two bookings in the same instant still rotate.
    last_rr: std::sync::Mutex<DateTime<Utc>>,
}

// ---------------------------------------------------------------------------------------------
// Requests and responses
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct AvailabilityQuery {
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// Days to show from `from` when `to` is left out (default 14, at most 62).
    pub days: Option<u32>,
    pub service_id: Option<String>,
    pub staff_id: Option<String>,
    /// Inventory calendars: seats wanted (default 1).
    pub seats: Option<u32>,
    /// Show times in this time zone (the customer's). Default: the calendar's.
    pub tz: Option<String>,
    pub location: Option<CustomerLocation>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Coverage {
    /// The calendar doesn't route by address.
    NotRouted,
    Covered,
    /// Nobody covers the address. If `request_only` is true the customer can still send a request.
    NoCoverage,
}

#[derive(Clone, Debug, Serialize)]
pub struct OpenTime {
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    /// In the customer's time zone.
    pub local: String,
    pub staff_free: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staff: Option<Vec<StaffPublic>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct OpenDate {
    pub date: NaiveDate,
    pub staff_free: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct OpenSlot {
    pub slot_id: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub local: String,
    pub price_cents: i64,
    pub remaining: u32,
    pub label: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Availability {
    pub calendar_id: String,
    pub kind: CalendarKind,
    pub timezone: String,
    pub coverage: Coverage,
    /// True when no time can be booked directly but a request for manual dispatch can be sent.
    pub request_only: bool,
    pub duration_minutes: Option<u32>,
    pub price_cents: Option<i64>,
    pub times: Vec<OpenTime>,
    pub dates: Vec<OpenDate>,
    pub slots: Vec<OpenSlot>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct BookRequest {
    pub starts_at: Option<DateTime<Utc>>,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub slot_id: Option<String>,
    pub seats: Option<u32>,
    pub attendees: Vec<String>,
    pub service_id: Option<String>,
    pub staff_id: Option<String>,
    pub customer: Customer,
    pub location: Option<CustomerLocation>,
    pub notes: Option<String>,
    /// Customer's time zone; repeating visits keep this wall-clock time.
    pub tz: Option<String>,
    /// Retry-safe: the same key returns the first answer instead of booking twice.
    pub idempotency_key: Option<String>,
    /// Set this for a repeating visit (appointment calendars).
    pub recurrence: Option<Recurrence>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct RescheduleRequest {
    pub starts_at: Option<DateTime<Utc>>,
    pub start_date: Option<NaiveDate>,
    pub end_date: Option<NaiveDate>,
    pub slot_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SkippedVisit {
    pub starts_at: DateTime<Utc>,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum BookOutcome {
    Booked {
        booking: BookingRecord,
    },
    /// Kept for manual dispatch; nobody was booked.
    Requested {
        request: UnassignedRequest,
    },
    Series {
        series: Series,
        booked: Vec<BookingRecord>,
        skipped: Vec<SkippedVisit>,
    },
}

// ---------------------------------------------------------------------------------------------
// Internal planning types
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Plan {
    /// No staff involved: today's behavior.
    NoStaff,
    /// Round robin pool (already filtered by service and territory), in no particular order.
    Pool {
        staff: Vec<CalendarStaff>,
        strategy: RrStrategy,
        routed: bool,
    },
    /// Everyone listed must be free.
    Collective {
        staff: Vec<CalendarStaff>,
    },
    NoCoverage,
}

struct StaffCtx {
    cs: CalendarStaff,
    tz: Tz,
    hours: WeeklyHours,
    busy: Vec<Interval>,
}

struct Resolved {
    service: Option<Service>,
    duration: u32,
    buffer_before: u32,
    buffer_after: u32,
}

impl Resolved {
    fn claim_iv(&self, start: DateTime<Utc>) -> Interval {
        Interval::new(
            start - Duration::minutes(self.buffer_before as i64),
            start + Duration::minutes((self.duration + self.buffer_after) as i64),
        )
    }
    fn booking_iv(&self, start: DateTime<Utc>) -> Interval {
        Interval::new(start, start + Duration::minutes(self.duration as i64))
    }
}

fn in_hours(ctx_tz: Tz, hours: &WeeklyHours, iv: Interval) -> bool {
    let w = open_windows(ctx_tz, hours, iv);
    w.len() == 1 && w[0] == iv
}

impl StaffCtx {
    fn free(&self, booking: Interval, claim: Interval, need_hours: bool) -> bool {
        (!need_hours || in_hours(self.tz, &self.hours, booking)) && !any_overlap(&self.busy, &claim)
    }
}

fn public(cs: &CalendarStaff) -> StaffPublic {
    StaffPublic {
        id: cs.staff.id.clone(),
        name: cs.staff.name.clone(),
    }
}

fn new_id(prefix: &str) -> String {
    format!("{prefix}{}", Uuid::new_v4().simple())
}

impl Engine {
    pub fn new(
        store: Arc<dyn OptionsStore>,
        host: Arc<dyn CoreSwiftHost>,
        features: FeatureSwitches,
        transport: Arc<dyn WebhookTransport>,
    ) -> Self {
        Engine {
            store,
            host,
            features,
            transport,
            limiter: RateLimiter::default(),
            in_flight: Mutex::new(HashSet::new()),
            last_rr: std::sync::Mutex::new(DateTime::<Utc>::MIN_UTC),
        }
    }

    pub fn with_rate_limit(mut self, per_minute: u32) -> Self {
        self.limiter = RateLimiter::new(per_minute);
        self
    }

    fn rr_stamp(&self) -> DateTime<Utc> {
        let mut g = self.last_rr.lock().expect("rr clock");
        let now = self.host.now().max(*g + Duration::microseconds(1));
        *g = now;
        now
    }

    pub async fn calendar(&self, calendar_id: &str) -> Result<HostCalendar> {
        self.host
            .calendar(calendar_id)
            .await?
            .ok_or_else(|| CalError::not_found("calendar not found"))
    }

    pub async fn options(&self, calendar_id: &str) -> Result<CalendarOptions> {
        Ok(self
            .store
            .get_options(calendar_id)
            .await?
            .unwrap_or_else(|| CalendarOptions::defaults_for(calendar_id)))
    }

    fn display_tz(&self, cal: &HostCalendar, tz: Option<&str>) -> Result<Tz> {
        match tz {
            Some(s) if !s.trim().is_empty() => parse_tz(s),
            _ => Ok(cal.tz),
        }
    }

    fn horizon(&self, cal: &HostCalendar, now: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
        let earliest = now + Duration::minutes(cal.min_notice_minutes as i64);
        let days = if cal.max_days_ahead == 0 {
            60
        } else {
            cal.max_days_ahead
        };
        (earliest, now + Duration::days(days as i64))
    }

    // -----------------------------------------------------------------------------------------
    // Service menu
    // -----------------------------------------------------------------------------------------

    async fn resolve_service(
        &self,
        cal: &HostCalendar,
        opts: &CalendarOptions,
        service_id: Option<&str>,
    ) -> Result<Resolved> {
        let menu_on = self.features.service_menu && opts.service_menu;
        let mut service = None;
        if menu_on {
            let services: Vec<Service> = self
                .store
                .list_services(&cal.id)
                .await?
                .into_iter()
                .filter(|s| s.active)
                .collect();
            match service_id {
                Some(id) => {
                    service = Some(services.into_iter().find(|s| s.id == id).ok_or_else(|| {
                        CalError::not_found("that service isn't offered on this calendar")
                    })?);
                }
                None if !services.is_empty() && opts.require_service_choice => {
                    return Err(CalError::bad(
                        "service_id is required: pick one of this calendar's services",
                    ));
                }
                None => {}
            }
        } else if service_id.is_some() {
            return Err(CalError::FeatureOff("service menu"));
        }
        let duration = service
            .as_ref()
            .and_then(|s| s.duration_minutes)
            .unwrap_or(cal.default_duration_minutes)
            .max(5);
        Ok(Resolved {
            buffer_before: service
                .as_ref()
                .map(|s| s.buffer_before_minutes)
                .unwrap_or(0),
            buffer_after: service
                .as_ref()
                .map(|s| s.buffer_after_minutes)
                .unwrap_or(0),
            service,
            duration,
        })
    }

    // -----------------------------------------------------------------------------------------
    // Who can take the booking (round robin, collective, territory)
    // -----------------------------------------------------------------------------------------

    async fn plan(
        &self,
        cal: &HostCalendar,
        opts: &CalendarOptions,
        service: Option<&Service>,
        location: Option<CustomerLocation>,
        staff_pick: Option<&str>,
        actor: &Actor,
    ) -> Result<(Plan, Option<CustomerLocation>)> {
        // Owners and dispatchers can hand a booking to anyone on their account.
        if actor.is_owner()
            && let Some(pick) = staff_pick
        {
            let staff = self
                .store
                .get_staff(pick)
                .await?
                .filter(|s| s.tenant_id == cal.tenant_id);
            let staff = staff.ok_or_else(|| CalError::not_found("staff member not found"))?;
            let link = self
                .store
                .list_calendar_staff(&cal.id)
                .await?
                .into_iter()
                .find(|c| c.staff.id == pick)
                .map(|c| c.link)
                .unwrap_or(StaffLink {
                    calendar_id: cal.id.clone(),
                    staff_id: pick.to_string(),
                    priority: 100,
                    active: true,
                });
            return Ok((
                Plan::Pool {
                    staff: vec![CalendarStaff { staff, link }],
                    strategy: RrStrategy::Rotate,
                    routed: false,
                },
                location,
            ));
        }

        let linked: Vec<CalendarStaff> = self
            .store
            .list_calendar_staff(&cal.id)
            .await?
            .into_iter()
            .filter(|c| c.link.active && c.staff.active)
            .collect();

        let assignment = match &opts.assignment {
            Assignment::RoundRobin { .. } if !self.features.round_robin => Assignment::Off,
            Assignment::Collective { .. } if !self.features.collective => Assignment::Off,
            a => a.clone(),
        };
        if linked.is_empty() || assignment == Assignment::Off {
            if staff_pick.is_some() {
                return Err(CalError::bad("this calendar doesn't assign staff"));
            }
            return Ok((Plan::NoStaff, location));
        }

        if let Assignment::Collective { required_staff_ids } = &assignment {
            let staff: Vec<CalendarStaff> = if required_staff_ids.is_empty() {
                linked
            } else {
                let mut v = Vec::new();
                for id in required_staff_ids {
                    let cs = linked.iter().find(|c| &c.staff.id == id).ok_or_else(|| {
                        CalError::conflict("someone this calendar needs is no longer active on it")
                    })?;
                    v.push(cs.clone());
                }
                v
            };
            return Ok((Plan::Collective { staff }, location));
        }
        let strategy = match assignment {
            Assignment::RoundRobin { strategy } => strategy,
            _ => RrStrategy::Rotate,
        };

        // Service filter
        let mut pool: Vec<CalendarStaff> = linked
            .into_iter()
            .filter(|c| {
                service
                    .map(|s| s.staff_ids.is_empty() || s.staff_ids.contains(&c.staff.id))
                    .unwrap_or(true)
            })
            .collect();

        // Territory routing
        let routing = self.features.territory_routing
            && opts.territory.routing
            && pool.iter().any(|c| !c.staff.service_areas.is_empty());
        let mut location = location;
        if routing {
            let mut loc = location.clone().filter(|l| !l.is_empty()).ok_or_else(|| {
                CalError::bad("location is required for this calendar: send at least a zip code")
            })?;
            if (loc.lat.is_none() || loc.lon.is_none())
                && pool
                    .iter()
                    .any(|c| territory::needs_coordinates(&c.staff.service_areas))
                && let Some((lat, lon)) = self.host.geocode(&loc).await?
            {
                loc.lat = Some(lat);
                loc.lon = Some(lon);
            }
            pool.retain(|c| territory::covers(&c.staff.service_areas, &loc));
            location = Some(loc);
            if pool.is_empty() {
                return Ok((Plan::NoCoverage, location));
            }
        }

        if let Some(pick) = staff_pick {
            if !opts.customer_can_pick_staff {
                return Err(CalError::bad(
                    "this calendar doesn't let customers choose a staff member",
                ));
            }
            pool.retain(|c| c.staff.id == pick);
            if pool.is_empty() {
                return Err(CalError::bad(
                    "that staff member isn't available for this booking",
                ));
            }
        }
        if pool.is_empty() {
            return Err(CalError::conflict(
                "nobody on this calendar offers that service",
            ));
        }
        Ok((
            Plan::Pool {
                staff: pool,
                strategy,
                routed: routing,
            },
            location,
        ))
    }

    async fn staff_ctx(
        &self,
        cal: &HostCalendar,
        staff: &[CalendarStaff],
        window: Interval,
        now: DateTime<Utc>,
    ) -> Result<Vec<StaffCtx>> {
        let ids: Vec<String> = staff.iter().map(|c| c.staff.id.clone()).collect();
        let claims = self.store.staff_claims(&ids, window, now).await?;
        let mut out = Vec::with_capacity(staff.len());
        for cs in staff {
            let mut busy: Vec<Interval> = claims
                .iter()
                .filter(|c| c.staff_id == cs.staff.id)
                .map(|c| c.interval)
                .collect();
            busy.extend(self.host.staff_external_busy(&cs.staff, window).await?);
            out.push(StaffCtx {
                tz: cs.staff.tz.unwrap_or(cal.tz),
                hours: cs
                    .staff
                    .weekly_hours
                    .clone()
                    .unwrap_or_else(|| cal.weekly_hours.clone()),
                busy: merge(busy),
                cs: cs.clone(),
            });
        }
        Ok(out)
    }

    /// Pool in the order round robin should try them.
    async fn order_pool(
        &self,
        cal_id: &str,
        strategy: RrStrategy,
        mut pool: Vec<CalendarStaff>,
        around: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<Vec<CalendarStaff>> {
        let last = self.store.rr_last_assigned(cal_id).await?;
        let never = DateTime::<Utc>::MIN_UTC;
        let counts: HashMap<String, usize> = if strategy == RrStrategy::LeastBooked {
            let ids: Vec<String> = pool.iter().map(|c| c.staff.id.clone()).collect();
            let w = Interval::new(around - Duration::days(7), around + Duration::days(7));
            let mut m = HashMap::new();
            for c in self.store.staff_claims(&ids, w, now).await? {
                *m.entry(c.staff_id).or_insert(0) += 1;
            }
            m
        } else {
            HashMap::new()
        };
        pool.sort_by(|a, b| {
            let la = last.get(&a.staff.id).copied().unwrap_or(never);
            let lb = last.get(&b.staff.id).copied().unwrap_or(never);
            let by_last = la.cmp(&lb);
            let by_id = a.staff.id.cmp(&b.staff.id);
            match strategy {
                RrStrategy::Rotate => by_last
                    .then(a.link.priority.cmp(&b.link.priority))
                    .then(by_id),
                RrStrategy::LeastBooked => {
                    let ca = counts.get(&a.staff.id).copied().unwrap_or(0);
                    let cb = counts.get(&b.staff.id).copied().unwrap_or(0);
                    ca.cmp(&cb).then(by_last).then(by_id)
                }
                RrStrategy::Priority => a
                    .link
                    .priority
                    .cmp(&b.link.priority)
                    .then(by_last)
                    .then(by_id),
            }
        });
        Ok(pool)
    }

    // -----------------------------------------------------------------------------------------
    // Availability
    // -----------------------------------------------------------------------------------------

    pub async fn availability(
        &self,
        calendar_id: &str,
        q: AvailabilityQuery,
        actor: &Actor,
    ) -> Result<Availability> {
        let cal = self.calendar(calendar_id).await?;
        let opts = self.options(calendar_id).await?;
        let now = self.host.now();
        let tz = self.display_tz(&cal, q.tz.as_deref())?;
        let (earliest, latest) = self.horizon(&cal, now);
        let from = q.from.unwrap_or(now).max(now);
        let span = Duration::days(q.days.unwrap_or(14).clamp(1, 62) as i64);
        let to =
            q.to.unwrap_or(from + span)
                .min(from + Duration::days(62))
                .min(latest);
        let mut out = Availability {
            calendar_id: cal.id.clone(),
            kind: cal.kind,
            timezone: tz.name().to_string(),
            coverage: Coverage::NotRouted,
            request_only: false,
            duration_minutes: None,
            price_cents: None,
            times: vec![],
            dates: vec![],
            slots: vec![],
        };
        if to <= from {
            return Ok(out);
        }
        let window = Interval::new(from, to);

        if cal.kind == CalendarKind::Inventory {
            let seats = q.seats.unwrap_or(1).max(1);
            if seats > 1 && !self.features.group_seats {
                return Err(CalError::FeatureOff("group seats"));
            }
            let mut slots = self.host.list_slots(&cal.id, window).await?;
            slots.sort_by_key(|s| s.starts_at);
            out.slots = slots
                .into_iter()
                .filter(|s| s.remaining >= seats && s.starts_at >= earliest)
                .map(|s| OpenSlot {
                    local: local_label(s.starts_at, tz),
                    slot_id: s.id,
                    starts_at: s.starts_at,
                    ends_at: s.ends_at,
                    price_cents: s.price_cents * seats as i64,
                    remaining: s.remaining,
                    label: s.label,
                })
                .collect();
            return Ok(out);
        }

        let resolved = self
            .resolve_service(&cal, &opts, q.service_id.as_deref())
            .await?;
        let (plan, _loc) = self
            .plan(
                &cal,
                &opts,
                resolved.service.as_ref(),
                q.location.clone(),
                q.staff_id.as_deref(),
                actor,
            )
            .await?;
        out.coverage = match &plan {
            Plan::NoCoverage => Coverage::NoCoverage,
            Plan::Pool { routed: true, .. } => Coverage::Covered,
            _ => Coverage::NotRouted,
        };
        let show_staff = opts.customer_can_pick_staff || actor.is_owner();
        let pad = Interval::new(from - Duration::days(1), to + Duration::days(1));

        if cal.kind == CalendarKind::DateRange {
            let per_day = resolved
                .service
                .as_ref()
                .and_then(|s| s.per_day_price_cents)
                .unwrap_or(cal.per_day_price_cents);
            out.price_cents = Some(per_day);
            let first = from.with_timezone(&cal.tz).date_naive();
            let last = to.with_timezone(&cal.tz).date_naive();
            let ctx = match &plan {
                Plan::Pool { staff, .. } | Plan::Collective { staff } => {
                    self.staff_ctx(&cal, staff, pad, now).await?
                }
                _ => vec![],
            };
            let busy = if matches!(plan, Plan::NoStaff) {
                merge(self.host.calendar_busy(&cal.id, pad).await?)
            } else {
                vec![]
            };
            let mut d = first;
            while d <= last {
                let iv = Interval::new(
                    day_start(cal.tz, d),
                    day_start(cal.tz, d + Duration::days(1)),
                );
                {
                    let free = match &plan {
                        Plan::NoStaff => (!any_overlap(&busy, &iv)).then_some(0),
                        Plan::Pool { .. } => {
                            let n = ctx.iter().filter(|c| c.free(iv, iv, false)).count();
                            (n > 0).then_some(n)
                        }
                        Plan::Collective { .. } => ctx
                            .iter()
                            .all(|c| c.free(iv, iv, false))
                            .then_some(ctx.len()),
                        Plan::NoCoverage => None,
                    };
                    if let Some(n) = free {
                        out.dates.push(OpenDate {
                            date: d,
                            staff_free: n,
                        });
                    }
                }
                d += Duration::days(1);
            }
            if matches!(plan, Plan::NoCoverage) {
                out.request_only =
                    self.features.unassigned_fallback && opts.territory.fallback_no_coverage;
            }
            return Ok(out);
        }

        // Appointment
        let price = resolved
            .service
            .as_ref()
            .and_then(|s| s.price_cents)
            .unwrap_or(cal.price_cents);
        out.duration_minutes = Some(resolved.duration);
        out.price_cents = Some(price);
        let step = opts.slot_step_minutes.unwrap_or(resolved.duration);
        let dur = Duration::minutes(resolved.duration as i64);
        let label = |t: DateTime<Utc>| local_label(t, tz);
        match &plan {
            Plan::NoStaff | Plan::NoCoverage => {
                let wins = open_windows(cal.tz, &cal.weekly_hours, window);
                let busy = merge(self.host.calendar_busy(&cal.id, pad).await?);
                for t in starts_in(&wins, resolved.duration, step) {
                    if t < earliest || t + dur > to {
                        continue;
                    }
                    if matches!(plan, Plan::NoStaff) && any_overlap(&busy, &resolved.claim_iv(t)) {
                        continue;
                    }
                    out.times.push(OpenTime {
                        starts_at: t,
                        ends_at: t + dur,
                        local: label(t),
                        staff_free: 0,
                        staff: None,
                    });
                }
                if matches!(plan, Plan::NoCoverage) {
                    // Times from the calendar's hours, offered as preferred times on a request.
                    out.request_only =
                        self.features.unassigned_fallback && opts.territory.fallback_no_coverage;
                    if !out.request_only {
                        out.times.clear();
                    }
                }
            }
            Plan::Pool { staff, .. } => {
                let ctx = self.staff_ctx(&cal, staff, pad, now).await?;
                let mut by_start: BTreeMap<DateTime<Utc>, Vec<StaffPublic>> = BTreeMap::new();
                for c in &ctx {
                    for t in starts_in(
                        &open_windows(c.tz, &c.hours, window),
                        resolved.duration,
                        step,
                    ) {
                        if t < earliest || t + dur > to {
                            continue;
                        }
                        if !any_overlap(&c.busy, &resolved.claim_iv(t)) {
                            by_start.entry(t).or_default().push(public(&c.cs));
                        }
                    }
                }
                for (t, who) in by_start {
                    out.times.push(OpenTime {
                        starts_at: t,
                        ends_at: t + dur,
                        local: label(t),
                        staff_free: who.len(),
                        staff: show_staff.then_some(who),
                    });
                }
            }
            Plan::Collective { staff } => {
                let ctx = self.staff_ctx(&cal, staff, pad, now).await?;
                if let Some(first) = ctx.first() {
                    for t in starts_in(
                        &open_windows(first.tz, &first.hours, window),
                        resolved.duration,
                        step,
                    ) {
                        if t < earliest || t + dur > to {
                            continue;
                        }
                        if ctx
                            .iter()
                            .all(|c| c.free(resolved.booking_iv(t), resolved.claim_iv(t), true))
                        {
                            out.times.push(OpenTime {
                                starts_at: t,
                                ends_at: t + dur,
                                local: label(t),
                                staff_free: ctx.len(),
                                staff: show_staff
                                    .then(|| ctx.iter().map(|c| public(&c.cs)).collect()),
                            });
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------------------------
    // Booking
    // -----------------------------------------------------------------------------------------

    /// Book with retry safety: the same idempotency key returns the first answer.
    pub async fn book_idempotent(
        &self,
        calendar_id: &str,
        req: BookRequest,
        actor: &Actor,
    ) -> Result<Value> {
        let Some(key) = req.idempotency_key.clone().filter(|k| !k.trim().is_empty()) else {
            return serde_json::to_value(self.book(calendar_id, req, actor).await?)
                .map_err(CalError::store);
        };
        let cal = self.calendar(calendar_id).await?;
        if let Some(v) = self.store.get_idempotent(&cal.tenant_id, &key).await? {
            return Ok(v);
        }
        let slot = (cal.tenant_id.clone(), key.clone());
        if !self.in_flight.lock().await.insert(slot.clone()) {
            return Err(CalError::conflict(
                "a request with this idempotency key is still being processed",
            ));
        }
        let result = self.book(calendar_id, req, actor).await;
        self.in_flight.lock().await.remove(&slot);
        let v = serde_json::to_value(result?).map_err(CalError::store)?;
        self.store.put_idempotent(&cal.tenant_id, &key, &v).await?;
        Ok(v)
    }

    pub async fn book(
        &self,
        calendar_id: &str,
        req: BookRequest,
        actor: &Actor,
    ) -> Result<BookOutcome> {
        let cal = self.calendar(calendar_id).await?;
        let opts = self.options(calendar_id).await?;
        if req.recurrence.is_some() {
            return self.book_series(&cal, &opts, req, actor).await;
        }
        match cal.kind {
            CalendarKind::Appointment => self.book_appointment(&cal, &opts, req, actor).await,
            CalendarKind::DateRange => self.book_range(&cal, &opts, req, actor).await,
            CalendarKind::Inventory => self.book_slot(&cal, &opts, req, actor).await,
        }
    }

    async fn claim_one(
        &self,
        cal_id: &str,
        staff_ids: &[String],
        ivs: &[Interval],
        hold_min: u32,
        now: DateTime<Utc>,
    ) -> Result<Option<Uuid>> {
        let mut reqs = Vec::new();
        for (i, iv) in ivs.iter().enumerate() {
            for s in staff_ids {
                reqs.push(ClaimRequest {
                    staff_id: s.clone(),
                    calendar_id: cal_id.to_string(),
                    interval: *iv,
                    slot: i as u32,
                });
            }
        }
        match self
            .store
            .claim(
                &reqs,
                now,
                now + Duration::minutes(hold_min.clamp(1, 60) as i64),
            )
            .await?
        {
            ClaimResult::Held(h) => Ok(Some(h)),
            ClaimResult::Conflict { .. } => Ok(None),
        }
    }

    /// Try staff in order; the first one whose time can be claimed gets it.
    async fn claim_first(
        &self,
        cal: &HostCalendar,
        opts: &CalendarOptions,
        ctx: &[StaffCtx],
        booking: Interval,
        claim: Interval,
        need_hours: bool,
        now: DateTime<Utc>,
    ) -> Result<Option<(String, Uuid)>> {
        for c in ctx {
            if !c.free(booking, claim, need_hours) {
                continue;
            }
            if let Some(h) = self
                .claim_one(
                    &cal.id,
                    std::slice::from_ref(&c.cs.staff.id),
                    &[claim],
                    opts.hold_minutes,
                    now,
                )
                .await?
            {
                return Ok(Some((c.cs.staff.id.clone(), h)));
            }
        }
        Ok(None)
    }

    async fn request_for_dispatch(
        &self,
        cal: &HostCalendar,
        req: &BookRequest,
        reason: UnassignedReason,
        location: Option<CustomerLocation>,
        notes: Option<String>,
    ) -> Result<BookOutcome> {
        let r = UnassignedRequest {
            id: Uuid::new_v4(),
            tenant_id: cal.tenant_id.clone(),
            calendar_id: cal.id.clone(),
            reason,
            starts_at: req.starts_at,
            start_date: req.start_date,
            end_date: req.end_date,
            service_id: req.service_id.clone(),
            customer: req.customer.clone(),
            location,
            notes: notes.or_else(|| req.notes.clone()),
            status: UnassignedStatus::Open,
            booking_id: None,
            created_at: self.host.now(),
        };
        self.store.put_unassigned(&r).await?;
        self.emit(
            &cal.tenant_id,
            "dispatch.request_created",
            json!({ "request": r }),
        )
        .await?;
        Ok(BookOutcome::Requested { request: r })
    }

    fn fallback_allowed(&self, opts: &CalendarOptions, reason: UnassignedReason) -> bool {
        self.features.unassigned_fallback
            && match reason {
                UnassignedReason::NoCoverage => opts.territory.fallback_no_coverage,
                UnassignedReason::AllBusy => opts.territory.fallback_when_full,
            }
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize(
        &self,
        cal: &HostCalendar,
        mut hreq: HostBookingRequest,
        hold: Option<(Uuid, u32)>,
        actor: &Actor,
        emit: bool,
    ) -> Result<BookingRecord> {
        let hb = match self.host.create_booking(&hreq).await {
            Ok(b) => b,
            Err(e) => {
                if let Some((h, _)) = hold {
                    self.store.release_hold(h).await?;
                }
                return Err(e);
            }
        };
        if let Some((h, slot)) = hold {
            self.store
                .confirm_claims(h, &[(slot, hb.id.clone())])
                .await?;
        }
        let now = self.host.now();
        hreq.price_cents = hb.price_cents;
        let rec = BookingRecord {
            id: hb.id,
            tenant_id: cal.tenant_id.clone(),
            calendar_id: cal.id.clone(),
            kind: cal.kind,
            status: BookingStatus::Booked,
            starts_at: hreq.starts_at,
            ends_at: hreq.ends_at,
            start_date: hreq.start_date,
            end_date: hreq.end_date,
            slot_id: hreq.slot_id,
            seats: hreq.seats,
            attendees: hreq.attendees,
            staff_ids: hreq.staff_ids,
            service_id: hreq.service_id,
            contact_id: hreq.contact_id,
            series_id: hreq.series_id,
            customer: hreq.customer,
            location: hreq.location,
            price_cents: hb.price_cents,
            source: actor.source(),
            created_at: now,
            updated_at: now,
        };
        self.store.put_booking(&rec).await?;
        for s in &rec.staff_ids {
            self.store.rr_touch(&cal.id, s, self.rr_stamp()).await?;
        }
        if emit {
            self.after_event(BookingEvent::Created, &rec, None).await;
        }
        Ok(rec)
    }

    /// CoreSwift's automations, then the account's webhooks. Failures here never undo a booking.
    async fn after_event(&self, ev: BookingEvent, rec: &BookingRecord, previous: Option<Value>) {
        if let Err(e) = self.host.on_booking_event(ev, rec).await {
            tracing::warn!(error = %e, booking = %rec.id, "CoreSwift automation hook failed");
        }
        let kind = match ev {
            BookingEvent::Created => "booking.created",
            BookingEvent::Rescheduled => "booking.rescheduled",
            BookingEvent::Cancelled => "booking.cancelled",
        };
        let mut data = json!({ "booking": rec });
        if let Some(p) = previous {
            data["previous"] = p;
        }
        if let Err(e) = self.emit(&rec.tenant_id, kind, data).await {
            tracing::warn!(error = %e, "could not queue webhook");
        }
    }

    fn base_request(
        &self,
        cal: &HostCalendar,
        req: &BookRequest,
        contact_id: Option<String>,
        location: Option<CustomerLocation>,
    ) -> HostBookingRequest {
        HostBookingRequest {
            calendar_id: cal.id.clone(),
            kind: cal.kind,
            starts_at: None,
            ends_at: None,
            start_date: None,
            end_date: None,
            slot_id: None,
            seats: 1,
            attendees: vec![],
            staff_ids: vec![],
            service_id: req.service_id.clone(),
            service_name: None,
            price_cents: 0,
            customer: req.customer.clone(),
            contact_id,
            location,
            series_id: None,
            notes: req.notes.clone(),
        }
    }

    async fn book_appointment(
        &self,
        cal: &HostCalendar,
        opts: &CalendarOptions,
        req: BookRequest,
        actor: &Actor,
    ) -> Result<BookOutcome> {
        let start = req
            .starts_at
            .ok_or_else(|| CalError::bad("starts_at is required"))?;
        let now = self.host.now();
        let (earliest, latest) = self.horizon(cal, now);
        if !actor.is_owner() && (start < earliest || start > latest) {
            return Err(CalError::bad(
                "that time is outside this calendar's booking window",
            ));
        }
        let res = self
            .resolve_service(cal, opts, req.service_id.as_deref())
            .await?;
        let (plan, location) = self
            .plan(
                cal,
                opts,
                res.service.as_ref(),
                req.location.clone(),
                req.staff_id.as_deref(),
                actor,
            )
            .await?;
        let booking_iv = res.booking_iv(start);
        let claim_iv = res.claim_iv(start);

        if matches!(plan, Plan::NoCoverage) {
            if self.fallback_allowed(opts, UnassignedReason::NoCoverage) {
                return self
                    .request_for_dispatch(cal, &req, UnassignedReason::NoCoverage, location, None)
                    .await;
            }
            return Err(CalError::conflict("nobody covers that address yet"));
        }

        let contact_id = self
            .host
            .upsert_contact(&cal.tenant_id, &req.customer, location.as_ref())
            .await?;
        let mut hreq = self.base_request(cal, &req, contact_id, location.clone());
        hreq.starts_at = Some(booking_iv.start);
        hreq.ends_at = Some(booking_iv.end);
        hreq.service_name = res.service.as_ref().map(|s| s.name.clone());
        hreq.price_cents = res
            .service
            .as_ref()
            .and_then(|s| s.price_cents)
            .unwrap_or(cal.price_cents);
        let pad = Interval::new(
            claim_iv.start - Duration::days(1),
            claim_iv.end + Duration::days(1),
        );

        let hold = match &plan {
            Plan::NoStaff => {
                if !actor.is_owner() && !in_hours(cal.tz, &cal.weekly_hours, booking_iv) {
                    return Err(CalError::conflict("that time isn't open on this calendar"));
                }
                // CoreSwift's own booking code still checks this calendar for clashes.
                None
            }
            Plan::Collective { staff } => {
                let ctx = self.staff_ctx(cal, staff, pad, now).await?;
                if !ctx
                    .iter()
                    .all(|c| c.free(booking_iv, claim_iv, !actor.is_owner()))
                {
                    return Err(CalError::conflict(
                        "that time isn't free for everyone this booking needs",
                    ));
                }
                let ids: Vec<String> = staff.iter().map(|c| c.staff.id.clone()).collect();
                let h = self
                    .claim_one(&cal.id, &ids, &[claim_iv], opts.hold_minutes, now)
                    .await?
                    .ok_or_else(|| CalError::conflict("that time was just taken"))?;
                hreq.staff_ids = ids;
                Some((h, 0))
            }
            Plan::Pool {
                staff, strategy, ..
            } => {
                let ordered = self
                    .order_pool(&cal.id, *strategy, staff.clone(), start, now)
                    .await?;
                let ctx = self.staff_ctx(cal, &ordered, pad, now).await?;
                match self
                    .claim_first(
                        cal,
                        opts,
                        &ctx,
                        booking_iv,
                        claim_iv,
                        !actor.is_owner(),
                        now,
                    )
                    .await?
                {
                    Some((sid, h)) => {
                        hreq.staff_ids = vec![sid];
                        Some((h, 0))
                    }
                    None => {
                        if !actor.is_owner()
                            && self.fallback_allowed(opts, UnassignedReason::AllBusy)
                        {
                            return self
                                .request_for_dispatch(
                                    cal,
                                    &req,
                                    UnassignedReason::AllBusy,
                                    location,
                                    None,
                                )
                                .await;
                        }
                        return Err(CalError::conflict(
                            "that time was just taken, please pick another",
                        ));
                    }
                }
            }
            Plan::NoCoverage => unreachable!(),
        };
        let rec = self.finalize(cal, hreq, hold, actor, true).await?;
        Ok(BookOutcome::Booked { booking: rec })
    }

    fn range_days(&self, opts: &CalendarOptions, sd: NaiveDate, ed: NaiveDate) -> Result<i64> {
        if ed < sd {
            return Err(CalError::bad("end_date must be on or after start_date"));
        }
        let days = (ed - sd).num_days() + if opts.range_end_inclusive { 1 } else { 0 };
        if !(1..=366).contains(&days) {
            return Err(CalError::bad("a range must be 1–366 days"));
        }
        Ok(days)
    }

    fn range_iv(
        &self,
        cal: &HostCalendar,
        opts: &CalendarOptions,
        sd: NaiveDate,
        ed: NaiveDate,
    ) -> Interval {
        let end = if opts.range_end_inclusive {
            ed + Duration::days(1)
        } else {
            ed
        };
        Interval::new(day_start(cal.tz, sd), day_start(cal.tz, end))
    }

    async fn book_range(
        &self,
        cal: &HostCalendar,
        opts: &CalendarOptions,
        req: BookRequest,
        actor: &Actor,
    ) -> Result<BookOutcome> {
        let (Some(sd), Some(ed)) = (req.start_date, req.end_date) else {
            return Err(CalError::bad("start_date and end_date are required"));
        };
        let days = self.range_days(opts, sd, ed)?;
        let now = self.host.now();
        let today = now.with_timezone(&cal.tz).date_naive();
        let (_, latest) = self.horizon(cal, now);
        if !actor.is_owner() && (sd < today || day_start(cal.tz, sd) > latest) {
            return Err(CalError::bad(
                "those dates are outside this calendar's booking window",
            ));
        }
        let res = self
            .resolve_service(cal, opts, req.service_id.as_deref())
            .await?;
        let (plan, location) = self
            .plan(
                cal,
                opts,
                res.service.as_ref(),
                req.location.clone(),
                req.staff_id.as_deref(),
                actor,
            )
            .await?;
        if matches!(plan, Plan::NoCoverage) {
            if self.fallback_allowed(opts, UnassignedReason::NoCoverage) {
                return self
                    .request_for_dispatch(cal, &req, UnassignedReason::NoCoverage, location, None)
                    .await;
            }
            return Err(CalError::conflict("nobody covers that address yet"));
        }
        let iv = self.range_iv(cal, opts, sd, ed);
        let per_day = res
            .service
            .as_ref()
            .and_then(|s| s.per_day_price_cents)
            .unwrap_or(cal.per_day_price_cents);
        let contact_id = self
            .host
            .upsert_contact(&cal.tenant_id, &req.customer, location.as_ref())
            .await?;
        let mut hreq = self.base_request(cal, &req, contact_id, location.clone());
        hreq.start_date = Some(sd);
        hreq.end_date = Some(ed);
        hreq.price_cents = per_day * days;
        hreq.service_name = res.service.as_ref().map(|s| s.name.clone());
        let pad = Interval::new(iv.start - Duration::days(1), iv.end + Duration::days(1));

        let hold = match &plan {
            Plan::NoStaff => None,
            Plan::Collective { staff } => {
                let ids: Vec<String> = staff.iter().map(|c| c.staff.id.clone()).collect();
                let h = self
                    .claim_one(&cal.id, &ids, &[iv], opts.hold_minutes, now)
                    .await?
                    .ok_or_else(|| {
                        CalError::conflict(
                            "those dates aren't free for everyone this booking needs",
                        )
                    })?;
                hreq.staff_ids = ids;
                Some((h, 0))
            }
            Plan::Pool {
                staff, strategy, ..
            } => {
                let ordered = self
                    .order_pool(&cal.id, *strategy, staff.clone(), iv.start, now)
                    .await?;
                let ctx = self.staff_ctx(cal, &ordered, pad, now).await?;
                match self
                    .claim_first(cal, opts, &ctx, iv, iv, false, now)
                    .await?
                {
                    Some((sid, h)) => {
                        hreq.staff_ids = vec![sid];
                        Some((h, 0))
                    }
                    None => {
                        if !actor.is_owner()
                            && self.fallback_allowed(opts, UnassignedReason::AllBusy)
                        {
                            return self
                                .request_for_dispatch(
                                    cal,
                                    &req,
                                    UnassignedReason::AllBusy,
                                    location,
                                    None,
                                )
                                .await;
                        }
                        return Err(CalError::conflict(
                            "those dates were just taken, please pick others",
                        ));
                    }
                }
            }
            Plan::NoCoverage => unreachable!(),
        };
        let rec = self.finalize(cal, hreq, hold, actor, true).await?;
        Ok(BookOutcome::Booked { booking: rec })
    }

    async fn book_slot(
        &self,
        cal: &HostCalendar,
        opts: &CalendarOptions,
        req: BookRequest,
        actor: &Actor,
    ) -> Result<BookOutcome> {
        let slot_id = req
            .slot_id
            .clone()
            .ok_or_else(|| CalError::bad("slot_id is required"))?;
        let slot = self
            .host
            .slot(&slot_id)
            .await?
            .filter(|s| s.calendar_id == cal.id)
            .ok_or_else(|| CalError::not_found("slot not found on this calendar"))?;
        let seats = req.seats.unwrap_or(1);
        if seats == 0 {
            return Err(CalError::bad("seats must be 1 or more"));
        }
        if seats > 1 {
            if !self.features.group_seats {
                return Err(CalError::FeatureOff("group seats"));
            }
            if !actor.is_owner() && seats > opts.seats.max_per_booking {
                return Err(CalError::bad(format!(
                    "one booking can take at most {} seats",
                    opts.seats.max_per_booking
                )));
            }
        }
        if !actor.is_owner() && seats < opts.seats.min_per_booking {
            return Err(CalError::bad(format!(
                "one booking needs at least {} seats",
                opts.seats.min_per_booking
            )));
        }
        if seats > slot.capacity {
            return Err(CalError::bad(format!(
                "this slot holds {} at most",
                slot.capacity
            )));
        }
        if opts.seats.collect_attendee_names && self.features.group_seats {
            let names: Vec<&String> = req
                .attendees
                .iter()
                .filter(|n| !n.trim().is_empty())
                .collect();
            if names.len() as u32 != seats {
                return Err(CalError::bad(format!(
                    "send one attendee name per seat ({seats})"
                )));
            }
        }
        // A fast, friendly answer. The real guard is CoreSwift's atomic seat check in create_booking.
        if slot.remaining < seats {
            return Err(CalError::conflict(if slot.remaining == 0 {
                "this slot is sold out".to_string()
            } else {
                format!("only {} spots left in this slot", slot.remaining)
            }));
        }
        let contact_id = self
            .host
            .upsert_contact(&cal.tenant_id, &req.customer, req.location.as_ref())
            .await?;
        let mut hreq = self.base_request(cal, &req, contact_id, req.location.clone());
        hreq.slot_id = Some(slot.id.clone());
        hreq.starts_at = Some(slot.starts_at);
        hreq.ends_at = Some(slot.ends_at);
        hreq.seats = seats;
        hreq.attendees = req.attendees.clone();
        hreq.price_cents = slot.price_cents * seats as i64;
        let rec = self.finalize(cal, hreq, None, actor, true).await?;
        Ok(BookOutcome::Booked { booking: rec })
    }

    // -----------------------------------------------------------------------------------------
    // Recurring series
    // -----------------------------------------------------------------------------------------

    async fn book_series(
        &self,
        cal: &HostCalendar,
        opts: &CalendarOptions,
        req: BookRequest,
        actor: &Actor,
    ) -> Result<BookOutcome> {
        if cal.kind != CalendarKind::Appointment {
            return Err(CalError::bad(
                "repeating bookings are for appointment calendars",
            ));
        }
        if !self.features.recurring {
            return Err(CalError::FeatureOff("recurring"));
        }
        if !opts.recurring.allowed {
            return Err(CalError::bad(
                "this calendar doesn't take repeating bookings",
            ));
        }
        let rec = req.recurrence.clone().expect("checked by caller");
        if !opts.recurring.frequencies.contains(&rec.frequency) {
            return Err(CalError::bad(
                "this calendar doesn't offer that kind of repeat",
            ));
        }
        if rec.every > opts.recurring.max_interval {
            return Err(CalError::bad(format!(
                "repeats can be at most every {}",
                opts.recurring.max_interval
            )));
        }
        let first = req
            .starts_at
            .ok_or_else(|| CalError::bad("starts_at is required"))?;
        let now = self.host.now();
        let (earliest, _) = self.horizon(cal, now);
        if !actor.is_owner() && first < earliest {
            return Err(CalError::bad(
                "that time is outside this calendar's booking window",
            ));
        }
        let tz = self.display_tz(cal, req.tz.as_deref())?;
        let starts = occurrences(first, tz, &rec, opts.recurring.max_occurrences.max(1))?;
        let res = self
            .resolve_service(cal, opts, req.service_id.as_deref())
            .await?;
        let (plan, location) = self
            .plan(
                cal,
                opts,
                res.service.as_ref(),
                req.location.clone(),
                req.staff_id.as_deref(),
                actor,
            )
            .await?;
        if matches!(plan, Plan::NoCoverage) {
            if self.fallback_allowed(opts, UnassignedReason::NoCoverage) {
                let note = format!(
                    "Repeating request: {:?} every {}, {} visits",
                    rec.frequency,
                    rec.every,
                    starts.len()
                );
                return self
                    .request_for_dispatch(
                        cal,
                        &req,
                        UnassignedReason::NoCoverage,
                        location,
                        Some(note),
                    )
                    .await;
            }
            return Err(CalError::conflict("nobody covers that address yet"));
        }
        let all_or_nothing = opts.recurring.policy == SeriesPolicy::AllOrNothing;
        let need_hours = !actor.is_owner();
        let pad = Interval::new(
            res.claim_iv(starts[0]).start - Duration::days(1),
            res.claim_iv(*starts.last().unwrap()).end + Duration::days(1),
        );
        let local = |t: DateTime<Utc>| local_label(t, tz);

        // visit index -> (staff ids, hold, slot inside the hold)
        let mut assigned: BTreeMap<usize, (Vec<String>, Option<(Uuid, u32)>)> = BTreeMap::new();
        let mut skipped: Vec<SkippedVisit> = vec![];
        let mut holds: Vec<Uuid> = vec![];

        macro_rules! fail_all {
            ($msg:expr) => {{
                for h in &holds {
                    self.store.release_hold(*h).await?;
                }
                return Err(CalError::conflict($msg));
            }};
        }

        match &plan {
            Plan::NoStaff => {
                let busy = merge(self.host.calendar_busy(&cal.id, pad).await?);
                for (i, t) in starts.iter().enumerate() {
                    let ok = (!need_hours
                        || in_hours(cal.tz, &cal.weekly_hours, res.booking_iv(*t)))
                        && !any_overlap(&busy, &res.claim_iv(*t));
                    if ok {
                        assigned.insert(i, (vec![], None));
                    } else if all_or_nothing {
                        fail_all!(format!(
                            "the visit on {} isn't free, so no visits were booked",
                            local(*t)
                        ));
                    } else {
                        skipped.push(SkippedVisit {
                            starts_at: *t,
                            reason: "not free".into(),
                        });
                    }
                }
            }
            Plan::Collective { staff } => {
                let ctx = self.staff_ctx(cal, staff, pad, now).await?;
                let ids: Vec<String> = staff.iter().map(|c| c.staff.id.clone()).collect();
                let free: Vec<bool> = starts
                    .iter()
                    .map(|t| {
                        ctx.iter()
                            .all(|c| c.free(res.booking_iv(*t), res.claim_iv(*t), need_hours))
                    })
                    .collect();
                if all_or_nothing {
                    if let Some(i) = free.iter().position(|f| !f) {
                        fail_all!(format!(
                            "the visit on {} isn't free for everyone needed, so no visits were booked",
                            local(starts[i])
                        ));
                    }
                    let ivs: Vec<Interval> = starts.iter().map(|t| res.claim_iv(*t)).collect();
                    match self
                        .claim_one(&cal.id, &ids, &ivs, opts.hold_minutes, now)
                        .await?
                    {
                        Some(h) => {
                            holds.push(h);
                            for i in 0..starts.len() {
                                assigned.insert(i, (ids.clone(), Some((h, i as u32))));
                            }
                        }
                        None => fail_all!(
                            "one of those visits was just taken, so no visits were booked"
                        ),
                    }
                } else {
                    for (i, t) in starts.iter().enumerate() {
                        let got = if free[i] {
                            self.claim_one(
                                &cal.id,
                                &ids,
                                &[res.claim_iv(*t)],
                                opts.hold_minutes,
                                now,
                            )
                            .await?
                        } else {
                            None
                        };
                        match got {
                            Some(h) => {
                                holds.push(h);
                                assigned.insert(i, (ids.clone(), Some((h, 0))));
                            }
                            None => skipped.push(SkippedVisit {
                                starts_at: *t,
                                reason: "not free for everyone needed".into(),
                            }),
                        }
                    }
                }
            }
            Plan::Pool {
                staff, strategy, ..
            } => {
                let ordered = self
                    .order_pool(&cal.id, *strategy, staff.clone(), first, now)
                    .await?;
                let ctx = self.staff_ctx(cal, &ordered, pad, now).await?;
                if opts.recurring.keep_same_staff {
                    for c in &ctx {
                        if starts
                            .iter()
                            .all(|t| c.free(res.booking_iv(*t), res.claim_iv(*t), need_hours))
                        {
                            let ivs: Vec<Interval> =
                                starts.iter().map(|t| res.claim_iv(*t)).collect();
                            if let Some(h) = self
                                .claim_one(
                                    &cal.id,
                                    std::slice::from_ref(&c.cs.staff.id),
                                    &ivs,
                                    opts.hold_minutes,
                                    now,
                                )
                                .await?
                            {
                                holds.push(h);
                                for i in 0..starts.len() {
                                    assigned.insert(
                                        i,
                                        (vec![c.cs.staff.id.clone()], Some((h, i as u32))),
                                    );
                                }
                                break;
                            }
                        }
                    }
                }
                if assigned.is_empty() {
                    for (i, t) in starts.iter().enumerate() {
                        match self
                            .claim_first(
                                cal,
                                opts,
                                &ctx,
                                res.booking_iv(*t),
                                res.claim_iv(*t),
                                need_hours,
                                now,
                            )
                            .await?
                        {
                            Some((sid, h)) => {
                                holds.push(h);
                                assigned.insert(i, (vec![sid], Some((h, 0))));
                            }
                            None if all_or_nothing => fail_all!(format!(
                                "the visit on {} isn't free, so no visits were booked",
                                local(*t)
                            )),
                            None => skipped.push(SkippedVisit {
                                starts_at: *t,
                                reason: "nobody free".into(),
                            }),
                        }
                    }
                }
            }
            Plan::NoCoverage => unreachable!(),
        }

        if assigned.is_empty() {
            fail_all!("none of those visits are free");
        }

        let contact_id = self
            .host
            .upsert_contact(&cal.tenant_id, &req.customer, location.as_ref())
            .await?;
        let series_id = Uuid::new_v4();
        let price = res
            .service
            .as_ref()
            .and_then(|s| s.price_cents)
            .unwrap_or(cal.price_cents);
        let mut booked: Vec<BookingRecord> = vec![];
        let mut confirmations: HashMap<Uuid, Vec<(u32, String)>> = HashMap::new();
        for (i, (staff_ids, hold)) in &assigned {
            let t = starts[*i];
            let iv = res.booking_iv(t);
            let mut hreq = self.base_request(cal, &req, contact_id.clone(), location.clone());
            hreq.starts_at = Some(iv.start);
            hreq.ends_at = Some(iv.end);
            hreq.staff_ids = staff_ids.clone();
            hreq.series_id = Some(series_id);
            hreq.price_cents = price;
            hreq.service_name = res.service.as_ref().map(|s| s.name.clone());
            match self.host.create_booking(&hreq).await {
                Ok(hb) => {
                    if let Some((h, slot)) = hold {
                        confirmations
                            .entry(*h)
                            .or_default()
                            .push((*slot, hb.id.clone()));
                    }
                    let now2 = self.host.now();
                    booked.push(BookingRecord {
                        id: hb.id,
                        tenant_id: cal.tenant_id.clone(),
                        calendar_id: cal.id.clone(),
                        kind: cal.kind,
                        status: BookingStatus::Booked,
                        starts_at: hreq.starts_at,
                        ends_at: hreq.ends_at,
                        start_date: None,
                        end_date: None,
                        slot_id: None,
                        seats: 1,
                        attendees: vec![],
                        staff_ids: hreq.staff_ids,
                        service_id: hreq.service_id,
                        contact_id: hreq.contact_id,
                        series_id: Some(series_id),
                        customer: hreq.customer,
                        location: hreq.location,
                        price_cents: hb.price_cents,
                        source: actor.source(),
                        created_at: now2,
                        updated_at: now2,
                    });
                }
                Err(e) => {
                    if all_or_nothing {
                        for b in &booked {
                            let _ = self.host.cancel_booking(&b.id).await;
                        }
                        for h in &holds {
                            self.store.release_hold(*h).await?;
                        }
                        return Err(e);
                    }
                    skipped.push(SkippedVisit {
                        starts_at: t,
                        reason: e.to_string(),
                    });
                }
            }
        }
        for h in &holds {
            // Confirms the visits that were written and frees the rest of the hold.
            let list = confirmations.remove(h).unwrap_or_default();
            if list.is_empty() {
                self.store.release_hold(*h).await?;
            } else {
                self.store.confirm_claims(*h, &list).await?;
            }
        }
        if booked.is_empty() {
            return Err(CalError::conflict("none of those visits could be booked"));
        }
        let now = self.host.now();
        for b in &booked {
            self.store.put_booking(b).await?;
            for s in &b.staff_ids {
                self.store.rr_touch(&cal.id, s, self.rr_stamp()).await?;
            }
        }
        let series = Series {
            id: series_id,
            tenant_id: cal.tenant_id.clone(),
            calendar_id: cal.id.clone(),
            recurrence: rec,
            status: SeriesStatus::Active,
            booking_ids: booked.iter().map(|b| b.id.clone()).collect(),
            created_at: now,
        };
        self.store.put_series(&series).await?;
        for b in &booked {
            self.after_event(BookingEvent::Created, b, None).await;
        }
        skipped.sort_by_key(|s| s.starts_at);
        Ok(BookOutcome::Series {
            series,
            booked,
            skipped,
        })
    }

    pub async fn cancel_series(&self, series_id: Uuid) -> Result<Series> {
        let mut s = self
            .store
            .get_series(series_id)
            .await?
            .ok_or_else(|| CalError::not_found("series not found"))?;
        let now = self.host.now();
        for id in s.booking_ids.clone() {
            if let Some(b) = self.store.get_booking(&id).await?
                && b.status == BookingStatus::Booked
                && b.starts_at.map(|t| t > now).unwrap_or(true)
            {
                self.cancel(&id).await?;
            }
        }
        s.status = SeriesStatus::Cancelled;
        self.store.put_series(&s).await?;
        Ok(s)
    }

    // -----------------------------------------------------------------------------------------
    // Reschedule and cancel
    // -----------------------------------------------------------------------------------------

    pub async fn booking(&self, booking_id: &str) -> Result<BookingRecord> {
        self.store
            .get_booking(booking_id)
            .await?
            .ok_or_else(|| CalError::not_found("booking not found"))
    }

    pub async fn reschedule(
        &self,
        booking_id: &str,
        r: RescheduleRequest,
        actor: &Actor,
    ) -> Result<BookingRecord> {
        let mut rec = self.booking(booking_id).await?;
        if rec.status != BookingStatus::Booked {
            return Err(CalError::conflict("this booking is cancelled"));
        }
        let cal = self.calendar(&rec.calendar_id).await?;
        let opts = self.options(&cal.id).await?;
        let now = self.host.now();
        let (earliest, latest) = self.horizon(&cal, now);
        let previous = json!({
            "starts_at": rec.starts_at, "ends_at": rec.ends_at, "start_date": rec.start_date,
            "end_date": rec.end_date, "slot_id": rec.slot_id, "staff_ids": rec.staff_ids,
        });
        let service = match &rec.service_id {
            Some(id) => self.store.get_service(id).await?,
            None => None,
        };
        let bb = service
            .as_ref()
            .map(|s| s.buffer_before_minutes)
            .unwrap_or(0) as i64;
        let ba = service
            .as_ref()
            .map(|s| s.buffer_after_minutes)
            .unwrap_or(0) as i64;
        let mut new = HostReschedule {
            price_cents: rec.price_cents,
            staff_ids: rec.staff_ids.clone(),
            ..Default::default()
        };
        let old_claims: Vec<ClaimRequest>;
        let mut new_claim_iv: Option<Interval> = None;

        match cal.kind {
            CalendarKind::Appointment => {
                let start = r
                    .starts_at
                    .ok_or_else(|| CalError::bad("starts_at is required"))?;
                if !actor.is_owner() && (start < earliest || start > latest) {
                    return Err(CalError::bad(
                        "that time is outside this calendar's booking window",
                    ));
                }
                let (os, oe) = (rec.starts_at.unwrap_or(start), rec.ends_at.unwrap_or(start));
                let len = oe - os;
                new.starts_at = Some(start);
                new.ends_at = Some(start + len);
                let old_iv = Interval::new(os - Duration::minutes(bb), oe + Duration::minutes(ba));
                old_claims = rec
                    .staff_ids
                    .iter()
                    .map(|s| ClaimRequest {
                        staff_id: s.clone(),
                        calendar_id: cal.id.clone(),
                        interval: old_iv,
                        slot: 0,
                    })
                    .collect();
                new_claim_iv = Some(Interval::new(
                    start - Duration::minutes(bb),
                    start + len + Duration::minutes(ba),
                ));
                if rec.staff_ids.is_empty()
                    && !actor.is_owner()
                    && !in_hours(cal.tz, &cal.weekly_hours, Interval::new(start, start + len))
                {
                    return Err(CalError::conflict("that time isn't open on this calendar"));
                }
            }
            CalendarKind::DateRange => {
                let (Some(sd), Some(ed)) = (r.start_date, r.end_date) else {
                    return Err(CalError::bad("start_date and end_date are required"));
                };
                let days = self.range_days(&opts, sd, ed)?;
                let per_day = service
                    .as_ref()
                    .and_then(|s| s.per_day_price_cents)
                    .unwrap_or(cal.per_day_price_cents);
                new.start_date = Some(sd);
                new.end_date = Some(ed);
                new.price_cents = per_day * days;
                let (osd, oed) = (rec.start_date.unwrap_or(sd), rec.end_date.unwrap_or(ed));
                let old_iv = self.range_iv(&cal, &opts, osd, oed);
                old_claims = rec
                    .staff_ids
                    .iter()
                    .map(|s| ClaimRequest {
                        staff_id: s.clone(),
                        calendar_id: cal.id.clone(),
                        interval: old_iv,
                        slot: 0,
                    })
                    .collect();
                new_claim_iv = Some(self.range_iv(&cal, &opts, sd, ed));
            }
            CalendarKind::Inventory => {
                let slot_id = r
                    .slot_id
                    .clone()
                    .ok_or_else(|| CalError::bad("slot_id is required"))?;
                let slot = self
                    .host
                    .slot(&slot_id)
                    .await?
                    .filter(|s| s.calendar_id == cal.id)
                    .ok_or_else(|| CalError::not_found("slot not found on this calendar"))?;
                if Some(&slot.id) != rec.slot_id.as_ref() && slot.remaining < rec.seats {
                    return Err(CalError::conflict(
                        "that slot doesn't have enough spots left",
                    ));
                }
                new.slot_id = Some(slot.id.clone());
                new.starts_at = Some(slot.starts_at);
                new.ends_at = Some(slot.ends_at);
                new.price_cents = slot.price_cents * rec.seats as i64;
                old_claims = vec![];
            }
        }

        // Move staff claims first (same staff, else another eligible round-robin staff member).
        let mut moved = false;
        if let Some(iv) = new_claim_iv
            && !rec.staff_ids.is_empty()
        {
            let need_hours = cal.kind == CalendarKind::Appointment && !actor.is_owner();
            let booking_iv = Interval::new(
                new.starts_at.unwrap_or(iv.start),
                new.ends_at.unwrap_or(iv.end),
            );
            let mut candidates: Vec<Vec<String>> = vec![rec.staff_ids.clone()];
            if rec.staff_ids.len() == 1
                && matches!(opts.assignment, Assignment::RoundRobin { .. })
                && let Ok((
                    Plan::Pool {
                        staff, strategy, ..
                    },
                    _,
                )) = self
                    .plan(
                        &cal,
                        &opts,
                        service.as_ref(),
                        rec.location.clone(),
                        None,
                        &Actor::Customer,
                    )
                    .await
            {
                for c in self
                    .order_pool(&cal.id, strategy, staff, iv.start, now)
                    .await?
                {
                    if c.staff.id != rec.staff_ids[0] {
                        candidates.push(vec![c.staff.id.clone()]);
                    }
                }
            }
            let pad = Interval::new(iv.start - Duration::days(1), iv.end + Duration::days(1));
            for ids in candidates {
                if need_hours {
                    let linked = self.store.list_calendar_staff(&cal.id).await?;
                    let group: Vec<CalendarStaff> = linked
                        .into_iter()
                        .filter(|c| ids.contains(&c.staff.id))
                        .collect();
                    let ctx = self.staff_ctx(&cal, &group, pad, now).await?;
                    if ctx.len() != ids.len()
                        || !ctx.iter().all(|c| in_hours(c.tz, &c.hours, booking_iv))
                    {
                        continue;
                    }
                }
                let reqs: Vec<ClaimRequest> = ids
                    .iter()
                    .map(|s| ClaimRequest {
                        staff_id: s.clone(),
                        calendar_id: cal.id.clone(),
                        interval: iv,
                        slot: 0,
                    })
                    .collect();
                if let ClaimResult::Held(_) =
                    self.store.move_booking_claims(&rec.id, &reqs, now).await?
                {
                    new.staff_ids = ids;
                    moved = true;
                    break;
                }
            }
            if !moved {
                return Err(CalError::conflict(
                    "that time isn't free, please pick another",
                ));
            }
        }

        if let Err(e) = self.host.reschedule_booking(&rec.id, &new).await {
            if moved {
                // Put the old claims back.
                let _ = self
                    .store
                    .move_booking_claims(&rec.id, &old_claims, now)
                    .await;
            }
            return Err(e);
        }
        rec.starts_at = new.starts_at.or(rec.starts_at);
        rec.ends_at = new.ends_at.or(rec.ends_at);
        rec.start_date = new.start_date.or(rec.start_date);
        rec.end_date = new.end_date.or(rec.end_date);
        rec.slot_id = new.slot_id.or(rec.slot_id);
        rec.staff_ids = new.staff_ids;
        rec.price_cents = new.price_cents;
        rec.updated_at = self.host.now();
        self.store.put_booking(&rec).await?;
        self.after_event(BookingEvent::Rescheduled, &rec, Some(previous))
            .await;
        Ok(rec)
    }

    pub async fn cancel(&self, booking_id: &str) -> Result<BookingRecord> {
        let mut rec = self.booking(booking_id).await?;
        if rec.status == BookingStatus::Cancelled {
            return Ok(rec);
        }
        self.host.cancel_booking(&rec.id).await?;
        self.mark_cancelled(&mut rec).await?;
        Ok(rec)
    }

    /// Call this from CoreSwift's own cancel flow (its UI or older routes) so the staff member's
    /// time is freed and webhooks go out. Bookings the add-on never saw are ignored.
    pub async fn on_host_cancelled(&self, booking_id: &str) -> Result<()> {
        if let Some(mut rec) = self.store.get_booking(booking_id).await?
            && rec.status == BookingStatus::Booked
        {
            self.mark_cancelled(&mut rec).await?;
        }
        Ok(())
    }

    async fn mark_cancelled(&self, rec: &mut BookingRecord) -> Result<()> {
        self.store.release_booking(&rec.id).await?;
        rec.status = BookingStatus::Cancelled;
        rec.updated_at = self.host.now();
        self.store.put_booking(rec).await?;
        self.after_event(BookingEvent::Cancelled, rec, None).await;
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // Manual dispatch
    // -----------------------------------------------------------------------------------------

    /// Book a dispatch request to a chosen staff member or subcontractor, at the requested time or
    /// a new one. Their time is still protected against double booking.
    pub async fn assign_unassigned(
        &self,
        id: Uuid,
        staff_id: &str,
        change: RescheduleRequest,
    ) -> Result<BookingRecord> {
        let mut r = self
            .store
            .get_unassigned(id)
            .await?
            .ok_or_else(|| CalError::not_found("dispatch request not found"))?;
        if r.status != UnassignedStatus::Open {
            return Err(CalError::conflict("this request was already handled"));
        }
        let req = BookRequest {
            starts_at: change.starts_at.or(r.starts_at),
            start_date: change.start_date.or(r.start_date),
            end_date: change.end_date.or(r.end_date),
            service_id: r.service_id.clone(),
            staff_id: Some(staff_id.to_string()),
            customer: r.customer.clone(),
            location: r.location.clone(),
            notes: r.notes.clone(),
            ..Default::default()
        };
        let booking = match self.book(&r.calendar_id, req, &Actor::Dispatch).await? {
            BookOutcome::Booked { booking } => booking,
            _ => return Err(CalError::conflict("that request couldn't be booked")),
        };
        r.status = UnassignedStatus::Assigned;
        r.booking_id = Some(booking.id.clone());
        self.store.put_unassigned(&r).await?;
        Ok(booking)
    }

    pub async fn close_unassigned(&self, id: Uuid) -> Result<UnassignedRequest> {
        let mut r = self
            .store
            .get_unassigned(id)
            .await?
            .ok_or_else(|| CalError::not_found("dispatch request not found"))?;
        r.status = UnassignedStatus::Closed;
        self.store.put_unassigned(&r).await?;
        Ok(r)
    }

    // -----------------------------------------------------------------------------------------
    // Webhooks
    // -----------------------------------------------------------------------------------------

    /// Queue an event for every active endpoint of the account that listens for it.
    pub async fn emit(&self, tenant_id: &str, event_type: &str, data: Value) -> Result<()> {
        if !self.features.webhooks {
            return Ok(());
        }
        let endpoints = self.store.list_webhooks(tenant_id).await?;
        let now = self.host.now();
        let event_id = Uuid::new_v4();
        for ep in endpoints
            .into_iter()
            .filter(|e| e.active && (e.events.iter().any(|x| x == event_type || x == "*")))
        {
            let payload = json!({
                "id": format!("evt_{}", event_id.simple()),
                "type": event_type,
                "created_at": now,
                "data": data,
            });
            self.store
                .put_delivery(&WebhookDelivery {
                    id: Uuid::new_v4(),
                    endpoint_id: ep.id,
                    tenant_id: tenant_id.to_string(),
                    event_id,
                    event_type: event_type.to_string(),
                    payload,
                    status: DeliveryStatus::Pending,
                    attempts: 0,
                    next_attempt_at: now,
                    last_status: None,
                    last_error: None,
                    created_at: now,
                    delivered_at: None,
                })
                .await?;
        }
        Ok(())
    }

    /// Send one delivery now and record the result.
    pub async fn deliver(&self, mut d: WebhookDelivery) -> Result<WebhookDelivery> {
        let now = self.host.now();
        let Some(ep) = self
            .store
            .get_webhook(d.endpoint_id)
            .await?
            .filter(|e| e.active)
        else {
            d.status = DeliveryStatus::Dead;
            d.last_error = Some("the endpoint was removed or switched off".into());
            self.store.put_delivery(&d).await?;
            return Ok(d);
        };
        let body = serde_json::to_vec(&d.payload).map_err(CalError::store)?;
        let headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("CoreSwift-Event".to_string(), d.event_type.clone()),
            ("CoreSwift-Delivery".to_string(), d.id.to_string()),
            (
                "CoreSwift-Signature".to_string(),
                crate::webhooks::signature_header(&ep.secret, now.timestamp(), &body),
            ),
        ];
        d.attempts += 1;
        let result = self.transport.post(&ep.url, &headers, body).await;
        match result {
            Ok(code) if (200..300).contains(&code) => {
                d.status = DeliveryStatus::Delivered;
                d.last_status = Some(code);
                d.last_error = None;
                d.delivered_at = Some(now);
            }
            other => {
                match other {
                    Ok(code) => {
                        d.last_status = Some(code);
                        d.last_error = Some(format!("the endpoint answered {code}"));
                    }
                    Err(e) => {
                        d.last_status = None;
                        d.last_error = Some(e);
                    }
                }
                match crate::webhooks::next_attempt(d.attempts, now) {
                    Some(t) => d.next_attempt_at = t,
                    None => d.status = DeliveryStatus::Dead,
                }
            }
        }
        self.store.put_delivery(&d).await?;
        Ok(d)
    }

    /// Send whatever is due. Does nothing while the webhook_delivery switch is off.
    pub async fn process_due_webhooks(&self, limit: u32) -> Result<usize> {
        if !self.features.webhooks || !self.features.webhook_delivery {
            return Ok(0);
        }
        let due = self
            .store
            .take_due_deliveries(self.host.now(), limit)
            .await?;
        let n = due.len();
        for d in due {
            self.deliver(d).await?;
        }
        Ok(n)
    }
}

/// Runs `process_due_webhooks` every `every` seconds. CoreSwift starts this once at boot if it
/// wants deliveries sent (see INSTALL.md); nothing starts it automatically.
pub fn spawn_webhook_worker(
    engine: Arc<Engine>,
    every: std::time::Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(every);
        loop {
            tick.tick().await;
            if let Err(e) = engine.process_due_webhooks(50).await {
                tracing::warn!(error = %e, "webhook worker pass failed");
            }
        }
    })
}

pub(crate) fn staff_id() -> String {
    new_id("stf_")
}
pub(crate) fn service_id() -> String {
    new_id("svc_")
}
