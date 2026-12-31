//! Customer-facing routes: the booking widget (no sign-in), the `/v1` API for a customer's own
//! app (account API key), and iCal feeds (secret link).

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{AppState, api_key, key_calendar};
use crate::engine::{AvailabilityQuery, BookRequest, RescheduleRequest};
use crate::error::{CalError, Result};
use crate::host::{Access, HostCalendar};
use crate::ical::{FeedEvent, render};
use crate::keys::sha256_hex;
use crate::model::*;
use crate::time::Interval;

pub fn widget_routes() -> Router<AppState> {
    Router::new()
        .route("/booking/:cal/setup", get(widget_setup))
        .route("/booking/:cal/availability", post(widget_availability))
        .route("/booking/:cal/book", post(widget_book))
}

pub fn api_routes() -> Router<AppState> {
    Router::new()
        .route("/v1/calendars", get(v1_calendars))
        .route("/v1/calendars/:cal", get(v1_calendar))
        .route(
            "/v1/calendars/:cal/availability",
            get(v1_availability_get).post(v1_availability_post),
        )
        .route("/v1/bookings", post(v1_book))
        .route("/v1/bookings/:id", get(v1_get_booking))
        .route("/v1/bookings/:id/reschedule", post(v1_reschedule))
        .route("/v1/bookings/:id/cancel", post(v1_cancel))
}

pub fn feed_routes() -> Router<AppState> {
    Router::new().route("/ical/:token", get(ical_feed))
}

/// What a booking page or app needs to draw the form: services, choosable staff, whether an
/// address is needed, repeat and seat options.
pub(crate) async fn setup(e: &AppState, cal: &HostCalendar) -> Result<Value> {
    let opts = e.options(&cal.id).await?;
    let services: Vec<Service> = if e.features.service_menu && opts.service_menu {
        e.store
            .list_services(&cal.id)
            .await?
            .into_iter()
            .filter(|s| s.active)
            .collect()
    } else {
        vec![]
    };
    let linked: Vec<CalendarStaff> = e
        .store
        .list_calendar_staff(&cal.id)
        .await?
        .into_iter()
        .filter(|c| c.link.active && c.staff.active)
        .collect();
    let assigns = !linked.is_empty() && opts.assignment != Assignment::Off;
    let routed = assigns
        && e.features.territory_routing
        && opts.territory.routing
        && linked.iter().any(|c| !c.staff.service_areas.is_empty());
    let staff: Vec<StaffPublic> = if assigns && opts.customer_can_pick_staff {
        linked
            .iter()
            .map(|c| StaffPublic {
                id: c.staff.id.clone(),
                name: c.staff.name.clone(),
            })
            .collect()
    } else {
        vec![]
    };
    let recurring =
        e.features.recurring && opts.recurring.allowed && cal.kind == CalendarKind::Appointment;
    // Whether the owner has set up ANY of the add-on's options on this calendar. The booking page
    // uses it to decide between the existing flow and the add-on flow, so a calendar with no staff,
    // no services menu and no routing keeps behaving exactly as it did before.
    let configured = !services.is_empty() || !linked.is_empty() || routed;
    Ok(json!({
        "configured": configured,
        "calendar": { "id": cal.id, "name": cal.name, "kind": cal.kind, "timezone": cal.tz.name() },
        "services": services.iter().map(|s| json!({
            "id": s.id, "name": s.name, "description": s.description,
            "duration_minutes": s.duration_minutes.unwrap_or(cal.default_duration_minutes),
            "price_cents": s.price_cents.unwrap_or(cal.price_cents),
            "per_day_price_cents": s.per_day_price_cents.unwrap_or(cal.per_day_price_cents),
        })).collect::<Vec<_>>(),
        "service_required": !services.is_empty() && opts.require_service_choice,
        "staff_choice": staff,
        "location_required": routed,
        "recurring": if recurring { json!({ "frequencies": opts.recurring.frequencies, "max_occurrences": opts.recurring.max_occurrences, "max_interval": opts.recurring.max_interval }) } else { Value::Null },
        "seats": if cal.kind == CalendarKind::Inventory && e.features.group_seats { json!(opts.seats) } else { Value::Null },
    }))
}

// ---------------------------------------------------------------------------------------------
// Widget (public booking page / embed)
// ---------------------------------------------------------------------------------------------

async fn public_cal(e: &AppState, cal: &str) -> Result<HostCalendar> {
    e.host
        .authorize(None, Some(cal), Access::PublicBook)
        .await?;
    e.calendar(cal).await
}

async fn widget_setup(State(e): State<AppState>, Path(cal): Path<String>) -> Result<Json<Value>> {
    let c = public_cal(&e, &cal).await?;
    Ok(Json(setup(&e, &c).await?))
}

async fn widget_availability(
    State(e): State<AppState>,
    Path(cal): Path<String>,
    Json(q): Json<AvailabilityQuery>,
) -> Result<Json<Value>> {
    public_cal(&e, &cal).await?;
    Ok(Json(
        serde_json::to_value(e.availability(&cal, q, &Actor::Customer).await?)
            .map_err(CalError::store)?,
    ))
}

async fn widget_book(
    State(e): State<AppState>,
    Path(cal): Path<String>,
    Json(mut r): Json<BookRequest>,
) -> Result<Json<Value>> {
    public_cal(&e, &cal).await?;
    // Scope a page's retry key to this calendar and customer so nobody can read another's answer.
    if let Some(k) = r.idempotency_key.take() {
        let who = r
            .customer
            .email
            .clone()
            .or(r.customer.phone.clone())
            .unwrap_or_default();
        r.idempotency_key = Some(format!("widget:{cal}:{who}:{k}"));
    }
    Ok(Json(e.book_idempotent(&cal, r, &Actor::Customer).await?))
}

// ---------------------------------------------------------------------------------------------
// /v1 for a customer's own app
// ---------------------------------------------------------------------------------------------

async fn v1_calendars(State(e): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    let key = api_key(&e, &headers, Scope::Read).await?;
    let cals = e.host.list_calendars(&key.tenant_id).await?;
    Ok(Json(json!({
        "calendars": cals.iter().map(|c| json!({ "id": c.id, "name": c.name, "kind": c.kind, "timezone": c.tz.name() })).collect::<Vec<_>>()
    })))
}

async fn v1_calendar(
    State(e): State<AppState>,
    headers: HeaderMap,
    Path(cal): Path<String>,
) -> Result<Json<Value>> {
    let key = api_key(&e, &headers, Scope::Read).await?;
    let c = key_calendar(&e, &key, &cal).await?;
    Ok(Json(setup(&e, &c).await?))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct AvailabilityParams {
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
    days: Option<u32>,
    service_id: Option<String>,
    staff_id: Option<String>,
    seats: Option<u32>,
    tz: Option<String>,
    address: Option<String>,
    zip: Option<String>,
    state: Option<String>,
    county: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
}

impl From<AvailabilityParams> for AvailabilityQuery {
    fn from(p: AvailabilityParams) -> Self {
        let loc = CustomerLocation {
            address: p.address,
            zip: p.zip,
            state: p.state,
            county: p.county,
            lat: p.lat,
            lon: p.lon,
        };
        AvailabilityQuery {
            from: p.from,
            to: p.to,
            days: p.days,
            service_id: p.service_id,
            staff_id: p.staff_id,
            seats: p.seats,
            tz: p.tz,
            location: (!loc.is_empty()).then_some(loc),
        }
    }
}

async fn v1_availability_get(
    State(e): State<AppState>,
    headers: HeaderMap,
    Path(cal): Path<String>,
    Query(p): Query<AvailabilityParams>,
) -> Result<Json<Value>> {
    let key = api_key(&e, &headers, Scope::Read).await?;
    key_calendar(&e, &key, &cal).await?;
    let a = e
        .availability(&cal, p.into(), &Actor::ApiKey { key_id: key.id })
        .await?;
    Ok(Json(serde_json::to_value(a).map_err(CalError::store)?))
}

async fn v1_availability_post(
    State(e): State<AppState>,
    headers: HeaderMap,
    Path(cal): Path<String>,
    Json(q): Json<AvailabilityQuery>,
) -> Result<Json<Value>> {
    let key = api_key(&e, &headers, Scope::Read).await?;
    key_calendar(&e, &key, &cal).await?;
    let a = e
        .availability(&cal, q, &Actor::ApiKey { key_id: key.id })
        .await?;
    Ok(Json(serde_json::to_value(a).map_err(CalError::store)?))
}

#[derive(Deserialize)]
struct V1Book {
    calendar_id: String,
    #[serde(flatten)]
    req: BookRequest,
}

async fn v1_book(
    State(e): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<V1Book>,
) -> Result<Json<Value>> {
    let key = api_key(&e, &headers, Scope::Book).await?;
    key_calendar(&e, &key, &b.calendar_id).await?;
    let mut req = b.req;
    // Body field or Idempotency-Key header, scoped to this API key.
    let k = req.idempotency_key.take().or_else(|| {
        headers
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    });
    req.idempotency_key = k.map(|s| format!("api:{}:{s}", key.id));
    Ok(Json(
        e.book_idempotent(&b.calendar_id, req, &Actor::ApiKey { key_id: key.id })
            .await?,
    ))
}

async fn key_booking(
    e: &AppState,
    headers: &HeaderMap,
    id: &str,
    scope: Scope,
) -> Result<(ApiKey, BookingRecord)> {
    let key = api_key(e, headers, scope).await?;
    let rec = e.booking(id).await?;
    if rec.tenant_id != key.tenant_id {
        return Err(CalError::not_found("booking not found"));
    }
    Ok((key, rec))
}

async fn v1_get_booking(
    State(e): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<BookingRecord>> {
    Ok(Json(key_booking(&e, &headers, &id, Scope::Read).await?.1))
}

async fn v1_reschedule(
    State(e): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(r): Json<RescheduleRequest>,
) -> Result<Json<BookingRecord>> {
    let (key, _) = key_booking(&e, &headers, &id, Scope::Book).await?;
    Ok(Json(
        e.reschedule(&id, r, &Actor::ApiKey { key_id: key.id })
            .await?,
    ))
}

async fn v1_cancel(
    State(e): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<BookingRecord>> {
    key_booking(&e, &headers, &id, Scope::Book).await?;
    Ok(Json(e.cancel(&id).await?))
}

// ---------------------------------------------------------------------------------------------
// iCal feed
// ---------------------------------------------------------------------------------------------

async fn ical_feed(State(e): State<AppState>, Path(token): Path<String>) -> Result<Response> {
    if !e.features.ical_feeds {
        return Err(CalError::FeatureOff("calendar feeds"));
    }
    let raw = token.trim_end_matches(".ics");
    let feed = e
        .store
        .feed_by_hash(&sha256_hex(raw))
        .await?
        .filter(|f| f.revoked_at.is_none())
        .ok_or_else(|| CalError::not_found("feed not found"))?;
    let now = e.host.now();
    let window = Interval::new(now - Duration::days(30), now + Duration::days(365));
    let (name, bookings) = match &feed.target {
        FeedTarget::Calendar { calendar_id } => {
            let cal = e.calendar(calendar_id).await?;
            if cal.tenant_id != feed.tenant_id {
                return Err(CalError::not_found("feed not found"));
            }
            (
                cal.name.clone(),
                e.store.bookings_for_calendar(calendar_id, window).await?,
            )
        }
        FeedTarget::Staff { staff_id } => {
            let s = e
                .store
                .get_staff(staff_id)
                .await?
                .filter(|s| s.tenant_id == feed.tenant_id)
                .ok_or_else(|| CalError::not_found("feed not found"))?;
            (
                s.name.clone(),
                e.store.bookings_for_staff(staff_id, window).await?,
            )
        }
    };
    let mut titles = std::collections::HashMap::new();
    let mut events = Vec::with_capacity(bookings.len());
    for b in &bookings {
        let key = (b.calendar_id.clone(), b.service_id.clone());
        if !titles.contains_key(&key) {
            let t = match &b.service_id {
                Some(id) => e.store.get_service(id).await?.map(|s| s.name),
                None => None,
            };
            let t = match t {
                Some(t) => t,
                None => e
                    .host
                    .calendar(&b.calendar_id)
                    .await?
                    .map(|c| c.name)
                    .unwrap_or_else(|| "Booking".into()),
            };
            titles.insert(key.clone(), t);
        }
        events.push(FeedEvent {
            booking: b,
            title: titles[&key].clone(),
        });
    }
    let body = render(&name, &events, now);
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/calendar; charset=utf-8"),
            (header::CACHE_CONTROL, "private, max-age=300"),
        ],
        body,
    )
        .into_response())
}
