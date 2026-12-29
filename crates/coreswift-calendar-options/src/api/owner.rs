//! Owner routes (signed in to CoreSwift). Mount under CoreSwift's auth middleware.

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{AppState, owner_ctx};
use crate::engine::{AvailabilityQuery, BookRequest, RescheduleRequest, service_id, staff_id};
use crate::error::{CalError, Result};
use crate::host::AuthContext;
use crate::keys::{
    API_KEY_PREFIX, FEED_TOKEN_PREFIX, WEBHOOK_SECRET_PREFIX, display_prefix, random_token,
    sha256_hex,
};
use crate::model::*;
use crate::time::{WeeklyHours, parse_tz};

type Ctx = Option<Extension<AuthContext>>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/calendar-options/features", get(features))
        .route(
            "/calendar-options/calendars/:cal/options",
            get(get_options).put(put_options),
        )
        .route(
            "/calendar-options/calendars/:cal/staff",
            get(list_staff).post(add_staff),
        )
        .route(
            "/calendar-options/calendars/:cal/staff/:staff",
            put(update_link).delete(unlink_staff),
        )
        .route("/calendar-options/staff", get(list_tenant_staff))
        .route("/calendar-options/staff/:staff", put(update_staff))
        .route(
            "/calendar-options/calendars/:cal/services",
            get(list_services).post(add_service),
        )
        .route(
            "/calendar-options/calendars/:cal/services/:svc",
            put(update_service).delete(delete_service),
        )
        .route(
            "/calendar-options/calendars/:cal/availability",
            post(availability),
        )
        .route("/calendar-options/calendars/:cal/bookings", post(book))
        .route("/calendar-options/bookings/:id", get(get_booking))
        .route(
            "/calendar-options/bookings/:id/reschedule",
            post(reschedule),
        )
        .route("/calendar-options/bookings/:id/cancel", post(cancel))
        .route("/calendar-options/series/:id", get(get_series))
        .route("/calendar-options/series/:id/cancel", post(cancel_series))
        .route(
            "/calendar-options/calendars/:cal/dispatch",
            get(list_dispatch),
        )
        .route(
            "/calendar-options/dispatch/:id/assign",
            post(assign_dispatch),
        )
        .route(
            "/calendar-options/dispatch/:id/close",
            post(close_dispatch),
        )
        .route(
            "/calendar-options/api-keys",
            get(list_keys).post(create_key),
        )
        .route("/calendar-options/api-keys/:id/revoke", post(revoke_key))
        .route(
            "/calendar-options/webhooks",
            get(list_webhooks).post(create_webhook),
        )
        .route(
            "/calendar-options/webhooks/:id",
            put(update_webhook).delete(delete_webhook),
        )
        .route("/calendar-options/webhooks/:id/test", post(test_webhook))
        .route(
            "/calendar-options/webhooks/:id/deliveries",
            get(list_deliveries),
        )
        .route(
            "/calendar-options/webhook-deliveries/:id/retry",
            post(retry_delivery),
        )
        .route("/calendar-options/feeds", get(list_feeds).post(create_feed))
        .route("/calendar-options/feeds/:id/revoke", post(revoke_feed))
}

async fn features(State(e): State<AppState>, ctx: Ctx) -> Result<Json<Value>> {
    owner_ctx(&e, ctx, None).await?;
    Ok(Json(
        json!({ "features": e.features, "webhook_events": WEBHOOK_EVENTS }),
    ))
}

// ---------------------------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------------------------

async fn get_options(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(cal): Path<String>,
) -> Result<Json<CalendarOptions>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    Ok(Json(e.options(&cal).await?))
}

async fn put_options(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(cal): Path<String>,
    Json(mut o): Json<CalendarOptions>,
) -> Result<Json<CalendarOptions>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    o.calendar_id = cal.clone();
    if !(1..=60).contains(&o.hold_minutes) {
        return Err(CalError::bad("hold_minutes must be 1 to 60"));
    }
    if o.seats.min_per_booking == 0
        || o.seats.max_per_booking < o.seats.min_per_booking
        || o.seats.max_per_booking > 1000
    {
        return Err(CalError::bad(
            "seats per booking: min at least 1, max at least min and at most 1000",
        ));
    }
    if !(1..=104).contains(&o.recurring.max_occurrences)
        || !(1..=12).contains(&o.recurring.max_interval)
    {
        return Err(CalError::bad(
            "recurring: max_occurrences 1 to 104 and max_interval 1 to 12",
        ));
    }
    if o.recurring.frequencies.is_empty() && o.recurring.allowed {
        return Err(CalError::bad(
            "pick at least one repeat frequency, or set recurring.allowed to false",
        ));
    }
    if let Some(s) = o.slot_step_minutes
        && !(5..=1440).contains(&s)
    {
        return Err(CalError::bad("slot_step_minutes must be 5 to 1440"));
    }
    if let Assignment::Collective { required_staff_ids } = &o.assignment {
        let linked = e.store.list_calendar_staff(&cal).await?;
        if let Some(missing) = required_staff_ids
            .iter()
            .find(|id| !linked.iter().any(|c| &c.staff.id == *id))
        {
            return Err(CalError::bad(format!(
                "{missing} isn't linked to this calendar"
            )));
        }
    }
    o.updated_at = Some(e.host.now());
    e.store.put_options(&o).await?;
    Ok(Json(o))
}

// ---------------------------------------------------------------------------------------------
// Staff / subcontractors
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
struct StaffInput {
    /// Link an existing staff member by id instead of creating one.
    id: Option<String>,
    name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    tz: Option<String>,
    weekly_hours: Option<WeeklyHours>,
    service_areas: Option<Vec<ServiceArea>>,
    external_ref: Option<String>,
    active: Option<bool>,
    priority: Option<i32>,
    link_active: Option<bool>,
}

fn apply_staff(s: &mut StaffMember, i: &StaffInput) -> Result<()> {
    if let Some(n) = &i.name {
        if n.trim().is_empty() {
            return Err(CalError::bad("name can't be empty"));
        }
        s.name = n.trim().to_string();
    }
    if i.email.is_some() {
        s.email = i.email.clone();
    }
    if i.phone.is_some() {
        s.phone = i.phone.clone();
    }
    if let Some(t) = &i.tz {
        s.tz = if t.trim().is_empty() {
            None
        } else {
            Some(parse_tz(t)?)
        };
    }
    if let Some(h) = &i.weekly_hours {
        h.validate()?;
        s.weekly_hours = Some(h.clone());
    }
    if let Some(a) = &i.service_areas {
        for area in a {
            if let ServiceArea::Radius { miles, lat, lon } = area
                && (*miles <= 0.0 || *miles > 3000.0 || lat.abs() > 90.0 || lon.abs() > 180.0)
            {
                return Err(CalError::bad(
                    "radius areas need a real point and 0 to 3000 miles",
                ));
            }
        }
        s.service_areas = a.clone();
    }
    if i.external_ref.is_some() {
        s.external_ref = i.external_ref.clone();
    }
    if let Some(a) = i.active {
        s.active = a;
    }
    Ok(())
}

async fn list_staff(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(cal): Path<String>,
) -> Result<Json<Vec<CalendarStaff>>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    Ok(Json(e.store.list_calendar_staff(&cal).await?))
}

async fn list_tenant_staff(State(e): State<AppState>, ctx: Ctx) -> Result<Json<Vec<StaffMember>>> {
    let c = owner_ctx(&e, ctx, None).await?;
    Ok(Json(e.store.list_tenant_staff(&c.tenant_id).await?))
}

async fn add_staff(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(cal): Path<String>,
    Json(i): Json<StaffInput>,
) -> Result<Json<CalendarStaff>> {
    let c = owner_ctx(&e, ctx, Some(&cal)).await?;
    let mut staff = match &i.id {
        Some(id) => e
            .store
            .get_staff(id)
            .await?
            .filter(|s| s.tenant_id == c.tenant_id)
            .ok_or_else(|| CalError::not_found("staff member not found"))?,
        None => {
            let name = i
                .name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .ok_or_else(|| CalError::bad("name is required"))?;
            StaffMember {
                id: staff_id(),
                tenant_id: c.tenant_id.clone(),
                name,
                email: None,
                phone: None,
                tz: None,
                weekly_hours: None,
                service_areas: vec![],
                external_ref: None,
                active: true,
                created_at: e.host.now(),
            }
        }
    };
    apply_staff(&mut staff, &i)?;
    e.store.upsert_staff(&staff).await?;
    let link = StaffLink {
        calendar_id: cal,
        staff_id: staff.id.clone(),
        priority: i.priority.unwrap_or(100),
        active: i.link_active.unwrap_or(true),
    };
    e.store.link_staff(&link).await?;
    Ok(Json(CalendarStaff { staff, link }))
}

async fn update_staff(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(sid): Path<String>,
    Json(i): Json<StaffInput>,
) -> Result<Json<StaffMember>> {
    let c = owner_ctx(&e, ctx, None).await?;
    let mut s = e
        .store
        .get_staff(&sid)
        .await?
        .filter(|s| s.tenant_id == c.tenant_id)
        .ok_or_else(|| CalError::not_found("staff member not found"))?;
    apply_staff(&mut s, &i)?;
    e.store.upsert_staff(&s).await?;
    Ok(Json(s))
}

#[derive(Deserialize)]
struct LinkInput {
    priority: Option<i32>,
    active: Option<bool>,
}

async fn update_link(
    State(e): State<AppState>,
    ctx: Ctx,
    Path((cal, sid)): Path<(String, String)>,
    Json(i): Json<LinkInput>,
) -> Result<Json<StaffLink>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    let mut link = e
        .store
        .list_calendar_staff(&cal)
        .await?
        .into_iter()
        .find(|c| c.staff.id == sid)
        .map(|c| c.link)
        .ok_or_else(|| CalError::not_found("that staff member isn't on this calendar"))?;
    if let Some(p) = i.priority {
        link.priority = p;
    }
    if let Some(a) = i.active {
        link.active = a;
    }
    e.store.link_staff(&link).await?;
    Ok(Json(link))
}

async fn unlink_staff(
    State(e): State<AppState>,
    ctx: Ctx,
    Path((cal, sid)): Path<(String, String)>,
) -> Result<Json<Value>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    e.store.unlink_staff(&cal, &sid).await?;
    Ok(Json(
        json!({ "removed": true, "note": "their existing bookings stay as they are" }),
    ))
}

// ---------------------------------------------------------------------------------------------
// Service menu
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct ServiceInput {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    duration_minutes: Option<u32>,
    #[serde(default)]
    price_cents: Option<i64>,
    #[serde(default)]
    per_day_price_cents: Option<i64>,
    #[serde(default)]
    buffer_before_minutes: u32,
    #[serde(default)]
    buffer_after_minutes: u32,
    #[serde(default)]
    staff_ids: Vec<String>,
    #[serde(default = "yes")]
    active: bool,
    #[serde(default)]
    sort_order: i32,
}

fn yes() -> bool {
    true
}

fn check_service(i: &ServiceInput) -> Result<()> {
    if i.name.trim().is_empty() {
        return Err(CalError::bad("name is required"));
    }
    if let Some(d) = i.duration_minutes
        && !(5..=1440).contains(&d)
    {
        return Err(CalError::bad("duration_minutes must be 5 to 1440"));
    }
    if i.price_cents.unwrap_or(0) < 0 || i.per_day_price_cents.unwrap_or(0) < 0 {
        return Err(CalError::bad("prices can't be negative"));
    }
    if i.buffer_before_minutes > 480 || i.buffer_after_minutes > 480 {
        return Err(CalError::bad("buffers can be at most 480 minutes"));
    }
    Ok(())
}

fn to_service(id: String, cal: String, i: ServiceInput) -> Service {
    Service {
        id,
        calendar_id: cal,
        name: i.name.trim().to_string(),
        description: i.description,
        duration_minutes: i.duration_minutes,
        price_cents: i.price_cents,
        per_day_price_cents: i.per_day_price_cents,
        buffer_before_minutes: i.buffer_before_minutes,
        buffer_after_minutes: i.buffer_after_minutes,
        staff_ids: i.staff_ids,
        active: i.active,
        sort_order: i.sort_order,
    }
}

async fn list_services(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(cal): Path<String>,
) -> Result<Json<Vec<Service>>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    Ok(Json(e.store.list_services(&cal).await?))
}

async fn add_service(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(cal): Path<String>,
    Json(i): Json<ServiceInput>,
) -> Result<Json<Service>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    if !e.features.service_menu {
        return Err(CalError::FeatureOff("service menu"));
    }
    check_service(&i)?;
    let s = to_service(service_id(), cal, i);
    e.store.upsert_service(&s).await?;
    Ok(Json(s))
}

async fn update_service(
    State(e): State<AppState>,
    ctx: Ctx,
    Path((cal, svc)): Path<(String, String)>,
    Json(i): Json<ServiceInput>,
) -> Result<Json<Service>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    e.store
        .get_service(&svc)
        .await?
        .filter(|s| s.calendar_id == cal)
        .ok_or_else(|| CalError::not_found("service not found"))?;
    check_service(&i)?;
    let s = to_service(svc, cal, i);
    e.store.upsert_service(&s).await?;
    Ok(Json(s))
}

async fn delete_service(
    State(e): State<AppState>,
    ctx: Ctx,
    Path((cal, svc)): Path<(String, String)>,
) -> Result<Json<Value>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    e.store
        .get_service(&svc)
        .await?
        .filter(|s| s.calendar_id == cal)
        .ok_or_else(|| CalError::not_found("service not found"))?;
    e.store.delete_service(&svc).await?;
    Ok(Json(json!({ "deleted": true })))
}

// ---------------------------------------------------------------------------------------------
// Owner booking tools
// ---------------------------------------------------------------------------------------------

async fn availability(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(cal): Path<String>,
    Json(q): Json<AvailabilityQuery>,
) -> Result<Json<Value>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    Ok(Json(
        serde_json::to_value(e.availability(&cal, q, &Actor::Owner).await?)
            .map_err(CalError::store)?,
    ))
}

async fn book(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(cal): Path<String>,
    Json(mut r): Json<BookRequest>,
) -> Result<Json<Value>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    r.idempotency_key = r.idempotency_key.take().map(|k| format!("owner:{cal}:{k}"));
    Ok(Json(e.book_idempotent(&cal, r, &Actor::Owner).await?))
}

async fn owned_booking(e: &AppState, ctx: Ctx, id: &str) -> Result<BookingRecord> {
    let rec = e.booking(id).await?;
    owner_ctx(e, ctx, Some(&rec.calendar_id)).await?;
    Ok(rec)
}

async fn get_booking(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<String>,
) -> Result<Json<BookingRecord>> {
    Ok(Json(owned_booking(&e, ctx, &id).await?))
}

async fn reschedule(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<String>,
    Json(r): Json<RescheduleRequest>,
) -> Result<Json<BookingRecord>> {
    owned_booking(&e, ctx, &id).await?;
    Ok(Json(e.reschedule(&id, r, &Actor::Owner).await?))
}

async fn cancel(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<String>,
) -> Result<Json<BookingRecord>> {
    owned_booking(&e, ctx, &id).await?;
    Ok(Json(e.cancel(&id).await?))
}

async fn get_series(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    let s = e
        .store
        .get_series(id)
        .await?
        .ok_or_else(|| CalError::not_found("series not found"))?;
    owner_ctx(&e, ctx, Some(&s.calendar_id)).await?;
    let mut visits = vec![];
    for b in &s.booking_ids {
        if let Some(r) = e.store.get_booking(b).await? {
            visits.push(r);
        }
    }
    Ok(Json(json!({ "series": s, "visits": visits })))
}

async fn cancel_series(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
) -> Result<Json<Series>> {
    let s = e
        .store
        .get_series(id)
        .await?
        .ok_or_else(|| CalError::not_found("series not found"))?;
    owner_ctx(&e, ctx, Some(&s.calendar_id)).await?;
    Ok(Json(e.cancel_series(id).await?))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct DispatchQuery {
    all: bool,
}

async fn list_dispatch(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(cal): Path<String>,
    Query(q): Query<DispatchQuery>,
) -> Result<Json<Vec<UnassignedRequest>>> {
    owner_ctx(&e, ctx, Some(&cal)).await?;
    Ok(Json(e.store.list_unassigned(&cal, !q.all).await?))
}

#[derive(Deserialize)]
struct AssignInput {
    staff_id: String,
    #[serde(flatten)]
    change: RescheduleRequest,
}

async fn assign_dispatch(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
    Json(i): Json<AssignInput>,
) -> Result<Json<BookingRecord>> {
    let r = e
        .store
        .get_unassigned(id)
        .await?
        .ok_or_else(|| CalError::not_found("dispatch request not found"))?;
    owner_ctx(&e, ctx, Some(&r.calendar_id)).await?;
    Ok(Json(e.assign_unassigned(id, &i.staff_id, i.change).await?))
}

async fn close_dispatch(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
) -> Result<Json<UnassignedRequest>> {
    let r = e
        .store
        .get_unassigned(id)
        .await?
        .ok_or_else(|| CalError::not_found("dispatch request not found"))?;
    owner_ctx(&e, ctx, Some(&r.calendar_id)).await?;
    Ok(Json(e.close_unassigned(id).await?))
}

// ---------------------------------------------------------------------------------------------
// API keys
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct KeyInput {
    name: String,
    #[serde(default = "default_scopes")]
    scopes: Vec<Scope>,
}

fn default_scopes() -> Vec<Scope> {
    vec![Scope::Read, Scope::Book]
}

async fn list_keys(State(e): State<AppState>, ctx: Ctx) -> Result<Json<Vec<ApiKey>>> {
    let c = owner_ctx(&e, ctx, None).await?;
    Ok(Json(e.store.list_api_keys(&c.tenant_id).await?))
}

async fn create_key(
    State(e): State<AppState>,
    ctx: Ctx,
    Json(i): Json<KeyInput>,
) -> Result<Json<Value>> {
    let c = owner_ctx(&e, ctx, None).await?;
    if !e.features.api_keys {
        return Err(CalError::FeatureOff("API keys"));
    }
    if i.name.trim().is_empty() {
        return Err(CalError::bad("give the key a name, like the app it's for"));
    }
    if i.scopes.is_empty() {
        return Err(CalError::bad("pick at least one scope: read or book"));
    }
    let raw = random_token(API_KEY_PREFIX, 24)?;
    let key = ApiKey {
        id: Uuid::new_v4(),
        tenant_id: c.tenant_id,
        name: i.name.trim().to_string(),
        prefix: display_prefix(&raw),
        hash: sha256_hex(&raw),
        scopes: i.scopes,
        created_at: e.host.now(),
        last_used_at: None,
        revoked_at: None,
    };
    e.store.put_api_key(&key).await?;
    Ok(Json(
        json!({ "key": raw, "api_key": key, "note": "Copy this key now. It won't be shown again." }),
    ))
}

async fn revoke_key(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiKey>> {
    let c = owner_ctx(&e, ctx, None).await?;
    let mut k = e
        .store
        .get_api_key(id)
        .await?
        .filter(|k| k.tenant_id == c.tenant_id)
        .ok_or_else(|| CalError::not_found("API key not found"))?;
    if k.revoked_at.is_none() {
        k.revoked_at = Some(e.host.now());
        e.store.put_api_key(&k).await?;
    }
    Ok(Json(k))
}

// ---------------------------------------------------------------------------------------------
// Webhooks
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct WebhookInput {
    url: String,
    #[serde(default)]
    events: Option<Vec<String>>,
    #[serde(default)]
    active: Option<bool>,
}

fn check_events(ev: &[String]) -> Result<()> {
    if ev.is_empty() {
        return Err(CalError::bad("pick at least one event"));
    }
    for x in ev {
        if x != "*" && !WEBHOOK_EVENTS.contains(&x.as_str()) {
            return Err(CalError::bad(format!(
                "unknown event {x}; use one of {}",
                WEBHOOK_EVENTS.join(", ")
            )));
        }
    }
    Ok(())
}

async fn list_webhooks(State(e): State<AppState>, ctx: Ctx) -> Result<Json<Vec<WebhookEndpoint>>> {
    let c = owner_ctx(&e, ctx, None).await?;
    Ok(Json(e.store.list_webhooks(&c.tenant_id).await?))
}

async fn create_webhook(
    State(e): State<AppState>,
    ctx: Ctx,
    Json(i): Json<WebhookInput>,
) -> Result<Json<Value>> {
    let c = owner_ctx(&e, ctx, None).await?;
    if !e.features.webhooks {
        return Err(CalError::FeatureOff("webhooks"));
    }
    let url = crate::webhooks::validate_url(&i.url)?;
    let events = i
        .events
        .unwrap_or_else(|| WEBHOOK_EVENTS.iter().map(|s| s.to_string()).collect());
    check_events(&events)?;
    if e.store.list_webhooks(&c.tenant_id).await?.len() >= 20 {
        return Err(CalError::bad("an account can have up to 20 webhook URLs"));
    }
    let secret = random_token(WEBHOOK_SECRET_PREFIX, 24)?;
    let w = WebhookEndpoint {
        id: Uuid::new_v4(),
        tenant_id: c.tenant_id,
        url: url.to_string(),
        secret: secret.clone(),
        events,
        active: i.active.unwrap_or(true),
        created_at: e.host.now(),
    };
    e.store.put_webhook(&w).await?;
    Ok(Json(
        json!({ "webhook": w, "signing_secret": secret, "note": "Copy the signing secret now. It won't be shown again." }),
    ))
}

async fn owned_webhook(e: &AppState, ctx: Ctx, id: Uuid) -> Result<WebhookEndpoint> {
    let c = owner_ctx(e, ctx, None).await?;
    e.store
        .get_webhook(id)
        .await?
        .filter(|w| w.tenant_id == c.tenant_id)
        .ok_or_else(|| CalError::not_found("webhook not found"))
}

async fn update_webhook(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
    Json(i): Json<WebhookInput>,
) -> Result<Json<WebhookEndpoint>> {
    let mut w = owned_webhook(&e, ctx, id).await?;
    w.url = crate::webhooks::validate_url(&i.url)?.to_string();
    if let Some(ev) = i.events {
        check_events(&ev)?;
        w.events = ev;
    }
    if let Some(a) = i.active {
        w.active = a;
    }
    e.store.put_webhook(&w).await?;
    Ok(Json(w))
}

async fn delete_webhook(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    owned_webhook(&e, ctx, id).await?;
    e.store.delete_webhook(id).await?;
    Ok(Json(json!({ "deleted": true })))
}

/// Sends one "ping" event to this URL now, only because the owner pressed Test.
async fn test_webhook(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
) -> Result<Json<WebhookDelivery>> {
    let w = owned_webhook(&e, ctx, id).await?;
    if !e.features.webhook_delivery {
        return Err(CalError::FeatureOff("webhook delivery"));
    }
    let now = e.host.now();
    let event_id = Uuid::new_v4();
    let d = WebhookDelivery {
        id: Uuid::new_v4(),
        endpoint_id: w.id,
        tenant_id: w.tenant_id.clone(),
        event_id,
        event_type: "ping".into(),
        payload: json!({ "id": format!("evt_{}", event_id.simple()), "type": "ping", "created_at": now, "data": { "message": "Test from CoreSwift" } }),
        status: DeliveryStatus::Pending,
        attempts: 0,
        next_attempt_at: now,
        last_status: None,
        last_error: None,
        created_at: now,
        delivered_at: None,
    };
    e.store.put_delivery(&d).await?;
    let mut d = e.deliver(d).await?;
    // A test is one try; don't keep retrying it.
    if d.status == DeliveryStatus::Pending {
        d.status = DeliveryStatus::Dead;
        e.store.put_delivery(&d).await?;
    }
    Ok(Json(d))
}

async fn list_deliveries(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<WebhookDelivery>>> {
    owned_webhook(&e, ctx, id).await?;
    Ok(Json(e.store.list_deliveries(id, 100).await?))
}

async fn retry_delivery(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
) -> Result<Json<WebhookDelivery>> {
    let c = owner_ctx(&e, ctx, None).await?;
    let d = e
        .store
        .get_delivery(id)
        .await?
        .filter(|d| d.tenant_id == c.tenant_id)
        .ok_or_else(|| CalError::not_found("delivery not found"))?;
    if d.status == DeliveryStatus::Delivered {
        return Ok(Json(d));
    }
    if !e.features.webhook_delivery {
        return Err(CalError::FeatureOff("webhook delivery"));
    }
    Ok(Json(e.deliver(d).await?))
}

// ---------------------------------------------------------------------------------------------
// Calendar feeds
// ---------------------------------------------------------------------------------------------

async fn list_feeds(State(e): State<AppState>, ctx: Ctx) -> Result<Json<Vec<FeedToken>>> {
    let c = owner_ctx(&e, ctx, None).await?;
    Ok(Json(e.store.list_feeds(&c.tenant_id).await?))
}

async fn create_feed(
    State(e): State<AppState>,
    ctx: Ctx,
    Json(target): Json<FeedTarget>,
) -> Result<Json<Value>> {
    if !e.features.ical_feeds {
        return Err(CalError::FeatureOff("calendar feeds"));
    }
    let c = match &target {
        FeedTarget::Calendar { calendar_id } => owner_ctx(&e, ctx, Some(calendar_id)).await?,
        FeedTarget::Staff { staff_id } => {
            let c = owner_ctx(&e, ctx, None).await?;
            e.store
                .get_staff(staff_id)
                .await?
                .filter(|s| s.tenant_id == c.tenant_id)
                .ok_or_else(|| CalError::not_found("staff member not found"))?;
            c
        }
    };
    let raw = random_token(FEED_TOKEN_PREFIX, 24)?;
    let f = FeedToken {
        id: Uuid::new_v4(),
        tenant_id: c.tenant_id,
        target,
        token_hash: sha256_hex(&raw),
        created_at: e.host.now(),
        revoked_at: None,
    };
    e.store.put_feed(&f).await?;
    Ok(Json(json!({
        "feed": f,
        "path": format!("/ical/{raw}.ics"),
        "note": "Add CoreSwift's address in front of this path and paste it into Google or Apple Calendar as a subscription. Anyone with the link can see these bookings, so revoke it if it leaks."
    })))
}

async fn revoke_feed(
    State(e): State<AppState>,
    ctx: Ctx,
    Path(id): Path<Uuid>,
) -> Result<Json<FeedToken>> {
    let c = owner_ctx(&e, ctx, None).await?;
    let mut f = e
        .store
        .get_feed(id)
        .await?
        .filter(|f| f.tenant_id == c.tenant_id)
        .ok_or_else(|| CalError::not_found("feed not found"))?;
    if f.revoked_at.is_none() {
        f.revoked_at = Some(e.host.now());
        e.store.put_feed(&f).await?;
    }
    Ok(Json(f))
}
