//! HTTP arms for the dispatch arm of a booking: the console / issued-key surface. Every arm is
//! scoped to the workspace on the credential; the body never chooses the tenant.
//!
//! While dispatch is off for a workspace (`tenants.settings -> dispatch -> enabled`) every JOB door
//! answers 503 with the plain sentence [`service::DISPATCH_OFF`], and the contractor list answers
//! an EMPTY list with `dispatch_enabled: false` so the directory's "Best of" tab renders honestly
//! instead of looking broken.

use axum::{
    extract::{Path, Query, State},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use std::collections::HashMap;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};

use super::service;

fn tenant_of(c: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn actor_of(c: &Claims) -> Option<Uuid> {
    Uuid::parse_str(&c.sub).ok()
}

/// An RFC 3339 instant, or a plain sentence naming the field that was not one.
fn parse_instant(field: &str, raw: &str) -> Result<chrono::DateTime<chrono::Utc>, AppError> {
    chrono::DateTime::parse_from_rfc3339(raw.trim())
        .map(|d| d.with_timezone(&chrono::Utc))
        .map_err(|_| {
            AppError::Validation(format!(
                "{field} must be an RFC 3339 instant, for example 2026-12-31T15:00:00Z"
            ))
        })
}

// -------------------------------------------------------------------------------------------------
// JOBS
// -------------------------------------------------------------------------------------------------

/// `POST /api/v1/jobs` — create one job from a directory booking.
///
/// IDEMPOTENT PER BOOKING: `(tenant_id, booking_id)` is unique, so a retried call returns the job
/// it already made (`created: false`) instead of making a second one. A booking with no customer
/// name and no location is refused rather than stored as an empty job.
#[derive(Debug, Deserialize)]
pub struct JobBody {
    pub booking_id: Option<String>,
    pub customer: Option<Value>,
    pub niche: Option<String>,
    pub scheduled_at: Option<String>,
    pub location: Option<Value>,
    /// The window the customer was promised ("between 1 and 3"). A job still not on site 15 minutes
    /// past the end of it is painted red on the owner's board.
    pub window_start: Option<String>,
    pub window_end: Option<String>,
    /// PREPAY (David 2026-12-31): the customer has already paid for this booking. Dispatch records
    /// it and shows it to the person doing the work — it never charges anybody.
    pub prepaid: Option<bool>,
    /// What the customer paid, in cents. A prepaid job must carry a positive amount: 0 would mean
    /// "free", which is a different thing.
    pub prepaid_cents: Option<i64>,
    /// The seller's own reference (payment id, receipt number).
    pub prepaid_reference: Option<String>,
    /// THE PRICE THE CUSTOMER WAS QUOTED, re-checked here (kanban t_e5e36ed6, David 2026-12-31).
    /// The answers and the amount travel with the job; the SERVER recomputes from the calendar's
    /// own pricing mode and refuses a mismatch — a tampered amount never becomes a job.
    pub price: Option<JobPrice>,
}

/// The calculator answers + the amount the seller charged. The amount is NOT trusted: it is
/// compared against what this calendar's pricing gives for these answers.
#[derive(Debug, Deserialize)]
pub struct JobPrice {
    pub calendar_id: Uuid,
    #[serde(default)]
    pub answers: crate::booking::calculator::Answers,
    pub quoted_cents: i64,
}

/// A booking error in the dispatch module's own vocabulary (one sentence, the right status).
fn booking_err(e: crate::booking::BookingError) -> AppError {
    use crate::booking::BookingError as B;
    match e {
        B::NotFound(w) => AppError::NotFound(w.to_string()),
        B::Invalid(m) => AppError::Validation(m),
        B::Conflict(m) => AppError::Conflict(m),
        B::Forbidden(m) => AppError::ForbiddenReason(m),
        B::Limit(m) => AppError::UpgradeRequired(m),
        B::NoPriceCalculator(m) => AppError::NotFound(m),
        B::Unauthorized(m) => AppError::ForbiddenReason(m),
        B::Db(err) => AppError::Database(err),
    }
}

fn dollars(cents: i64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

pub async fn create_job(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<JobBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let booking_id = body
        .booking_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            AppError::Validation(
                "booking_id is required — it is how a retried call finds the job it already made."
                    .into(),
            )
        })?
        .to_string();

    let customer = body.customer.unwrap_or_else(|| json!({}));
    if customer.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        return Err(AppError::Validation(
            "customer is required — send at least a name and a phone or email.".into(),
        ));
    }

    // ZIP -> CITY AT THE DOOR (David 2026-12-31): a booking often carries a ZIP and no city. The
    // city is what the subcontractor reads before accepting AND what decides who is offered the
    // work, so it is filled ONCE here; every later reader sees the same city.
    let mut location = body.location.unwrap_or_else(|| json!({}));
    if let Some(obj) = location.as_object_mut() {
        let has_city = obj
            .get("city")
            .and_then(|v| v.as_str())
            .map(|c| !c.trim().is_empty())
            .unwrap_or(false);
        if !has_city {
            let zip = obj
                .get("zip")
                .or_else(|| obj.get("postal_code"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            if let Some(zip) = zip {
                if let Some((city, state)) = service::city_for_zip(&s.db, &zip).await {
                    obj.insert("city".into(), json!(city));
                    // WHERE the city came from, so a reader can tell a stated city from a derived one
                    obj.insert("city_source".into(), json!("zip"));
                    let has_state = obj
                        .get("state")
                        .and_then(|v| v.as_str())
                        .map(|v| !v.trim().is_empty())
                        .unwrap_or(false);
                    if !has_state && !state.is_empty() {
                        obj.insert("state".into(), json!(state));
                    }
                }
            }
        }
    }
    let scheduled_at = match body.scheduled_at.as_deref().map(str::trim) {
        Some(v) if !v.is_empty() => Some(parse_instant("scheduled_at", v)?),
        _ => None,
    };
    let niche = body
        .niche
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let window_start = match body.window_start.as_deref().map(str::trim) {
        Some(v) if !v.is_empty() => Some(parse_instant("window_start", v)?),
        _ => None,
    };
    let window_end = match body.window_end.as_deref().map(str::trim) {
        Some(v) if !v.is_empty() => Some(parse_instant("window_end", v)?),
        _ => None,
    };
    if let (Some(a), Some(b)) = (window_start, window_end) {
        if b <= a {
            return Err(AppError::Validation(
                "window_end must be after window_start.".into(),
            ));
        }
    }

    // PREPAY: the account's own rule, then the facts of this job.
    let settings = service::read_settings(&s.db, tenant).await;
    let prepaid = body.prepaid.unwrap_or(false);
    let prepaid_cents = body.prepaid_cents.filter(|c| *c > 0);
    if prepaid && prepaid_cents.is_none() {
        return Err(AppError::Validation(
            "A prepaid job needs the amount the customer paid (prepaid_cents, in cents) — a              prepaid job with no amount cannot be shown to the subcontractor."
                .into(),
        ));
    }
    if !prepaid && body.prepaid_cents.is_some() {
        return Err(AppError::Validation(
            "prepaid_cents was sent but the job is not marked prepaid — send prepaid: true with              the amount, or leave both out."
                .into(),
        ));
    }
    if settings.prepay_required && !prepaid {
        return Err(AppError::Validation(
            "This account takes payment before the work starts, and this job is not prepaid. Send              prepaid: true with prepaid_cents once the customer has paid — or switch that rule off              in the dispatch settings."
                .into(),
        ));
    }
    let prepaid_reference = body
        .prepaid_reference
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);

    // THE PRICE, RE-CHECKED BY THE SERVER (David 2026-12-31). The seller sends the answers and
    // what it charged; the calendar's own pricing mode decides what those answers cost. A
    // mismatch is refused here, before anything is written — a tampered amount never becomes a
    // job. The amount that survives the check and its arithmetic are kept on the row.
    let mut price_cents: Option<i64> = None;
    let mut price_breakdown: Option<Value> = None;
    if let Some(p) = &body.price {
        let mut conn = s.db.acquire().await?;
        let row = crate::booking::service::get_calendar_pricing(&mut conn, tenant, p.calendar_id)
            .await
            .map_err(booking_err)?;
        drop(conn);
        let Some(row) = row else {
            return Err(AppError::Conflict(
                "This calendar has no price calculator set up, so the price sent with this job cannot be checked. Set the calculator up first, or send the job without a price.".into(),
            ));
        };
        let priced = crate::booking::calculator::price(&row.mode, &row.config, &p.answers)
            .map_err(AppError::Validation)?;
        if priced.price_cents != p.quoted_cents {
            return Err(AppError::Conflict(format!(
                "The price sent ({}) does not match what this calendar's calculator gives for those answers ({}). Nothing was created — send the amount the calculator returned.",
                dollars(p.quoted_cents),
                dollars(priced.price_cents)
            )));
        }
        price_cents = Some(priced.price_cents);
        price_breakdown = Some(json!({
            "calendar_id": p.calendar_id,
            "mode": row.mode,
            "answers": p.answers,
            "label": priced.label,
            "breakdown": priced.breakdown,
        }));
    }

    let new_id = Uuid::new_v4();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO dispatch_jobs (id, tenant_id, booking_id, customer, niche, scheduled_at, location,
                                   window_start, window_end,
                                   prepaid, prepaid_cents, prepaid_reference, prepaid_at,
                                   price_cents, price_breakdown)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12,
                 CASE WHEN $10 THEN now() ELSE NULL END,
                 $13, $14)
         ON CONFLICT (tenant_id, booking_id) DO NOTHING
         RETURNING id",
    )
    .bind(new_id)
    .bind(tenant)
    .bind(&booking_id)
    .bind(&customer)
    .bind(&niche)
    .bind(scheduled_at)
    .bind(&location)
    .bind(window_start)
    .bind(window_end)
    .bind(prepaid)
    .bind(prepaid_cents)
    .bind(&prepaid_reference)
    .bind(price_cents)
    .bind(&price_breakdown)
    .fetch_optional(&s.db)
    .await?;

    let created = inserted.is_some();
    let job_id = match inserted {
        Some(id) => {
            sqlx::query(
                "INSERT INTO dispatch_job_events (id, tenant_id, job_id, from_status, to_status, actor_id, metadata)
                 VALUES ($1, $2, $3, NULL, 'booked', $4, $5)",
            )
            .bind(Uuid::new_v4())
            .bind(tenant)
            .bind(id)
            .bind(actor_of(&c))
            .bind(json!({ "source": "api" }))
            .execute(&s.db)
            .await?;
            id
        }
        None => {
            sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM dispatch_jobs WHERE tenant_id = $1 AND booking_id = $2",
            )
            .bind(tenant)
            .bind(&booking_id)
            .fetch_one(&s.db)
            .await?
        }
    };

    let job = service::load_job(&s.db, tenant, job_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {job_id}")))?;

    Ok(Json(json!({ "job": job, "created": created })))
}

/// `GET /api/v1/jobs` — the workspace's jobs, newest first. Optional `?status=` and `?limit=`.
pub async fn list_jobs(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let status = q
        .get("status")
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    if status
        .as_deref()
        .is_some_and(|st| !service::STATUSES.contains(&st))
    {
        return Err(AppError::Validation(format!(
            "status must be one of: {}",
            service::STATUSES.join(", ")
        )));
    }
    let limit: i64 = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .map(|n| n.clamp(1, 200))
        .unwrap_or(50);

    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM dispatch_jobs
          WHERE tenant_id = $1 AND ($2::text IS NULL OR status = $2)
          ORDER BY created_at DESC
          LIMIT $3",
    )
    .bind(tenant)
    .bind(status.as_deref())
    .bind(limit)
    .fetch_all(&s.db)
    .await?;

    let mut jobs: Vec<Value> = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(j) = service::load_job(&s.db, tenant, id).await? {
            jobs.push(j);
        }
    }

    Ok(Json(json!({ "jobs": jobs, "count": jobs.len() })))
}

/// `GET /api/v1/jobs/:id` — one job. A job of another workspace is a 404, exactly like a missing
/// one, so an id cannot probe a neighbour.
pub async fn get_job(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let job = service::load_job(&s.db, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    Ok(Json(json!({ "job": job })))
}

/// `POST /api/v1/jobs/:id/assign` — send the job to one subcontractor. `booked → assigned`.
#[derive(Debug, Deserialize)]
pub struct AssignBody {
    pub subcontractor_id: Option<String>,
    /// What this job pays the subcontractor — shown on their own link before any work is done.
    pub pay_cents: Option<i64>,
    /// The MANDATORY items for this job (before photo, after photo, site clean …). Complete is
    /// refused while any of them is still open, so the checklist is a gate and not a note.
    pub checklist: Option<Vec<String>>,
}

pub async fn assign_job(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<AssignBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let raw = body.subcontractor_id.as_deref().unwrap_or("").trim();
    let contractor_id = Uuid::parse_str(raw).map_err(|_| {
        AppError::Validation(
            "subcontractor_id is required — the id GET /api/v1/contractors returns.".into(),
        )
    })?;
    service::owned_contractor(&s.db, tenant, contractor_id).await?;

    if let Some(pay) = body.pay_cents {
        if pay < 0 {
            return Err(AppError::Validation("pay_cents cannot be negative.".into()));
        }
        sqlx::query("UPDATE dispatch_jobs SET pay_cents = $3 WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .bind(pay)
            .execute(&s.db)
            .await?;
    }

    if let Some(items) = body.checklist.as_ref() {
        let stored: Vec<Value> = items
            .iter()
            .map(|i| i.trim())
            .filter(|i| !i.is_empty() && i.len() <= 200)
            .map(|i| json!({ "label": i, "done": false }))
            .collect();
        sqlx::query("UPDATE dispatch_jobs SET checklist = $3 WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .bind(Value::Array(stored))
            .execute(&s.db)
            .await?;
    }

    // WHICH SEND IS THIS? A job nobody has been sent to is ASSIGNED; a job already with somebody is
    // GIVEN TO SOMEBODY ELSE — which revokes their link in the same transaction.
    let current: Option<String> =
        sqlx::query_scalar("SELECT status FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&s.db)
            .await?;
    let current = current.ok_or_else(|| AppError::NotFound(format!("job {id}")))?;

    let reassigned = matches!(current.as_str(), "assigned" | "accepted");
    if !reassigned && current != "booked" {
        return Err(AppError::Conflict(format!(
            "This job is {current}, so it cannot be sent to a subcontractor."
        )));
    }

    if reassigned {
        let (job, from, _previous) =
            service::reassign_job(&s.db, tenant, id, contractor_id, actor_of(&c)).await?;
        service::emit_status_changed(&s.db, tenant, &job, &from, "assigned").await;
    } else {
        let (job, from) = service::move_job(
            &s.db,
            tenant,
            id,
            "assign",
            Some(contractor_id),
            actor_of(&c),
            json!({ "subcontractor_id": contractor_id }),
        )
        .await?;
        service::emit_status_changed(&s.db, tenant, &job, &from, "assigned").await;
    }

    // THE SUBCONTRACTOR'S OWN LINK: minted the moment the job is sent to them, scoped to this job
    // and this subcontractor. The owner texts it; the portal IS that link.
    service::create_portal_link(&s.db, tenant, id, contractor_id).await?;
    let job = service::load_job(&s.db, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    Ok(Json(json!({ "job": job, "reassigned": reassigned })))
}

/// `POST /api/v1/jobs/:id/accept` — the subcontractor accepted. `assigned → accepted`.
pub async fn accept_job(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;
    let (job, from) =
        service::move_job(&s.db, tenant, id, "accept", None, actor_of(&c), json!({})).await?;
    service::emit_status_changed(&s.db, tenant, &job, &from, "accepted").await;
    Ok(Json(json!({ "job": job })))
}

/// `POST /api/v1/jobs/:id/en-route` — the subcontractor is on the way. `accepted → en_route`.
pub async fn en_route_job(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;
    let (job, from) =
        service::move_job(&s.db, tenant, id, "en_route", None, actor_of(&c), json!({})).await?;
    service::emit_status_changed(&s.db, tenant, &job, &from, "en_route").await;
    Ok(Json(json!({ "job": job })))
}

/// `POST /api/v1/jobs/:id/start` — work has begun on site. `en_route → in_progress`. The GPS the
/// caller sends is kept on the move so the on-site check has a record to judge later.
#[derive(Debug, Deserialize)]
pub struct StartBody {
    pub gps: Option<Value>,
}

pub async fn start_job(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    body: Option<Json<StartBody>>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;
    let gps = body.and_then(|Json(b)| b.gps).unwrap_or(Value::Null);
    let (_moved, from) = service::move_job(
        &s.db,
        tenant,
        id,
        "start",
        None,
        actor_of(&c),
        json!({ "gps": gps }),
    )
    .await?;
    // GATE 2: the on-site check, measured against the job's own coordinates.
    let (miles, flagged) = service::record_start_gps(&s.db, tenant, id, &gps).await?;
    let job = service::load_job(&s.db, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    service::emit_status_changed(&s.db, tenant, &job, &from, "in_progress").await;
    Ok(Json(
        json!({ "job": job, "start_gps_miles": miles, "start_gps_flagged": flagged }),
    ))
}

/// `POST /api/v1/jobs/:id/proof` — the photos and the GPS of the work. Accepted while the job is
/// under way (`in_progress`) and kept after it is done.
#[derive(Debug, Deserialize)]
pub struct ProofBody {
    pub photo_url: Option<String>,
    pub photos: Option<Vec<String>>,
    pub gps: Option<Value>,
}

pub async fn add_proof(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<ProofBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let mut urls: Vec<String> = body.photos.unwrap_or_default();
    if let Some(one) = body.photo_url {
        urls.push(one);
    }
    let urls: Vec<String> = urls
        .into_iter()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty() && u.len() <= 2000)
        .collect();
    if urls.is_empty() {
        return Err(AppError::Validation(
            "send at least one photo: photo_url, or photos: [url, ...].".into(),
        ));
    }

    let current: Option<String> =
        sqlx::query_scalar("SELECT status FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&s.db)
            .await?;
    let current = current.ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    if !matches!(current.as_str(), "in_progress" | "done") {
        return Err(AppError::Conflict(format!(
            "This job is {current}, so proof cannot be added yet — start the work first."
        )));
    }

    let added = service::store_proof(
        &s.db,
        tenant,
        id,
        &urls,
        body.gps.as_ref().unwrap_or(&Value::Null),
        actor_of(&c),
    )
    .await?;

    let job = service::load_job(&s.db, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    Ok(Json(json!({ "job": job, "added": added })))
}

/// `POST /api/v1/jobs/:id/complete` — the work is done. `in_progress → done`, and REFUSED with no
/// proof on file: a job cannot be signed off with no photo of what was done.
///
/// `done` is NOT paid. Finishing only means the evidence is in; the payout door is
/// `POST /api/v1/jobs/:id/payout/settle`.
pub async fn complete_job(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let photos = service::proof_count(&s.db, tenant, id).await?;
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&s.db)
            .await?;
    let status = status.ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    if status == "in_progress" && photos == 0 {
        return Err(AppError::Conflict(
            "This job has no proof on file yet — add the before/after photos with POST /api/v1/jobs/:id/proof before completing it."
                .into(),
        ));
    }
    if status == "in_progress" {
        let checklist: Value = sqlx::query_scalar(
            "SELECT checklist FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2",
        )
        .bind(id)
        .bind(tenant)
        .fetch_one(&s.db)
        .await?;
        let open = service::open_checklist_items(&checklist);
        if open > 0 {
            return Err(AppError::Conflict(format!(
                "This job still has {open} checklist item(s) open — they have to be ticked off from the subcontractor's portal before the work can be marked done."
            )));
        }
    }

    let (job, from) = service::move_job(
        &s.db,
        tenant,
        id,
        "complete",
        None,
        actor_of(&c),
        json!({ "proof_photos": photos }),
    )
    .await?;
    service::emit_status_changed(&s.db, tenant, &job, &from, "done").await;
    // THE PAYOUT HOLD STARTS HERE: the customer has 72 hours to sign off or report a problem.
    service::start_signoff_hold(&s.db, tenant, id).await?;
    let job = service::load_job(&s.db, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    Ok(Json(json!({ "job": job })))
}

/// `POST /api/v1/jobs/:id/cancel` — the job is off. Allowed until the work is finished, and every
/// live subcontractor link for it dies in the same breath.
pub async fn cancel_job(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;
    let (job, from) =
        service::cancel_job(&s.db, tenant, id, actor_of(&c), json!({ "via": "api" })).await?;
    service::emit_status_changed(&s.db, tenant, &job, &from, "cancelled").await;
    Ok(Json(json!({ "job": job })))
}

/// `POST /api/v1/jobs/:id/payout/settle` — what the subcontractor is owed.
///
/// Two-step on purpose: the FIRST call records a PENDING payout (the job stays `done`), and only a
/// call with `confirmed: true` marks it paid — which is the moment the job itself reaches `paid`.
/// So an unconfirmed settlement never makes a job look paid.
#[derive(Debug, Deserialize)]
pub struct SettleBody {
    pub amount_cents: Option<i64>,
    pub confirmed: Option<bool>,
    pub external_reference: Option<String>,
}

pub async fn settle_payout(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<SettleBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let row = sqlx::query(
        "SELECT status, subcontractor_id FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&s.db)
    .await?;
    let row = row.ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    let status: String = row.get("status");
    let contractor_id: Option<Uuid> = row.get("subcontractor_id");

    // (status, amount_cents, contractor_id) of the payout if one is already on file.
    let existing: Option<(String, i64, Uuid)> = sqlx::query_as(
        "SELECT status, amount_cents, contractor_id
           FROM dispatch_payouts
          WHERE tenant_id = $1 AND job_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_optional(&s.db)
    .await?;

    let confirmed = body.confirmed.unwrap_or(false);

    if existing.is_none() {
        if status != "done" {
            return Err(AppError::Conflict(format!(
                "This job is {status}, so there is nothing to pay yet — it has to be done first."
            )));
        }
        let contractor_id = contractor_id.ok_or_else(|| {
            AppError::Validation(
                "This job has no subcontractor on it, so there is nobody to pay.".into(),
            )
        })?;
        let amount = body.amount_cents.ok_or_else(|| {
            AppError::Validation(
                "amount_cents is required — what this job pays the subcontractor.".into(),
            )
        })?;
        if amount < 0 {
            return Err(AppError::Validation(
                "amount_cents cannot be negative.".into(),
            ));
        }
        sqlx::query(
            "INSERT INTO dispatch_payouts (id, tenant_id, job_id, contractor_id, amount_cents, status, external_reference)
             VALUES ($1, $2, $3, $4, $5, 'pending', $6)",
        )
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(id)
        .bind(contractor_id)
        .bind(amount)
        .bind(body.external_reference.as_deref())
        .execute(&s.db)
        .await?;
    }

    if !confirmed {
        let job = service::load_job(&s.db, tenant, id)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
        return Ok(Json(json!({
            "job": job,
            "settled": false,
            "message": "The payout is recorded and pending. Send confirmed: true once the money has actually gone out — the job only becomes paid then.",
        })));
    }

    // CONFIRMED: the money went out. This is the only place a job reaches `paid`.
    sqlx::query(
        "UPDATE dispatch_payouts
            SET status = 'paid', paid_at = now(), updated_at = now(),
                external_reference = COALESCE($3, external_reference)
          WHERE tenant_id = $1 AND job_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .bind(body.external_reference.as_deref())
    .execute(&s.db)
    .await?;

    let (job, from) = service::move_job(
        &s.db,
        tenant,
        id,
        "settle",
        None,
        actor_of(&c),
        json!({ "external_reference": body.external_reference }),
    )
    .await?;
    service::emit_status_changed(&s.db, tenant, &job, &from, "paid").await;
    Ok(Json(json!({ "job": job, "settled": true })))
}

// -------------------------------------------------------------------------------------------------
// THE SWITCH — the owner's own setting, on a screen and over a key
// -------------------------------------------------------------------------------------------------

/// `GET /api/v1/dispatch/settings` (and `/api/dispatch/settings`) — whether dispatch is on for this
/// account and how long a subcontractor has to accept.
pub async fn get_settings(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let settings = service::read_settings(&s.db, tenant).await;
    Ok(Json(json!({
        "settings": settings,
        "defaults": service::DispatchSettings::default(),
        "bounds": { "min_accept_minutes": service::MIN_ACCEPT_MINUTES, "max_accept_minutes": service::MAX_ACCEPT_MINUTES },
    })))
}

/// `PUT /api/v1/dispatch/settings` — THE TOGGLE. Switching dispatch on is this call, not a deploy:
/// the moment it is on, the job doors answer 200 for this account instead of the 503 sentence.
#[derive(Debug, Deserialize)]
pub struct SettingsBody {
    pub enabled: Option<bool>,
    pub accept_minutes: Option<i64>,
    /// How far from the job's coordinates "started on site" may come from before it is flagged.
    pub gps_tolerance_miles: Option<f64>,
    /// Must a job be paid for before the work starts (David 2026-12-31)?
    pub prepay_required: Option<bool>,
}

pub async fn put_settings(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<SettingsBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let mut next = service::read_settings(&s.db, tenant).await;
    if let Some(e) = body.enabled {
        next.enabled = e;
    }
    if let Some(p) = body.prepay_required {
        next.prepay_required = p;
    }
    if let Some(m) = body.accept_minutes {
        if !(service::MIN_ACCEPT_MINUTES..=service::MAX_ACCEPT_MINUTES).contains(&m) {
            return Err(AppError::Validation(format!(
                "accept_minutes must be between {} and {}.",
                service::MIN_ACCEPT_MINUTES,
                service::MAX_ACCEPT_MINUTES
            )));
        }
        next.accept_minutes = m;
    }
    if let Some(g) = body.gps_tolerance_miles {
        if !(service::MIN_GPS_TOLERANCE_MILES..=service::MAX_GPS_TOLERANCE_MILES).contains(&g) {
            return Err(AppError::Validation(format!(
                "gps_tolerance_miles must be between {} and {}.",
                service::MIN_GPS_TOLERANCE_MILES,
                service::MAX_GPS_TOLERANCE_MILES
            )));
        }
        next.gps_tolerance_miles = g;
    }
    service::write_settings(&s.db, tenant, &next).await?;
    Ok(Json(json!({ "settings": next })))
}

// -------------------------------------------------------------------------------------------------
// CONTRACTORS
// -------------------------------------------------------------------------------------------------

/// `GET /api/v1/contractors` — the subcontractors behind the directory's "Best of" tab.
///
/// ANSWERS EMPTY (200, `dispatch_enabled: false`) while dispatch is off — the directory was told
/// the list is empty rather than missing, so its tab renders honestly before we switch anything on.
pub async fn list_contractors(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let enabled = service::dispatch_enabled(&s.db, tenant).await;
    if !enabled {
        return Ok(Json(json!({
            "contractors": [],
            "count": 0,
            "dispatch_enabled": false,
        })));
    }

    let niche = q
        .get("niche")
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    let rows: Vec<service::ContractorRow> = sqlx::query_as(
        "SELECT id, name, email, phone, status, niches, service_cities, created_at
           FROM dispatch_contractors
          WHERE tenant_id = $1 AND status = 'active'
            AND ($2::text IS NULL OR $2 = ANY(niches))
          ORDER BY name",
    )
    .bind(tenant)
    .bind(niche.as_deref())
    .fetch_all(&s.db)
    .await?;

    let contractors: Vec<Value> = rows.iter().map(service::contractor_view).collect();
    Ok(Json(json!({
        "contractors": contractors,
        "count": contractors.len(),
        "dispatch_enabled": true,
    })))
}

/// `GET /api/v1/contractors/:id` — one subcontractor, with the numbers about their work: how many
/// jobs they were given, how many are finished, and the rating customers gave them (null until
/// somebody rates them — never 0, which would read as a bad rating instead of no rating).
pub async fn get_contractor(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let row: Option<service::ContractorRow> = sqlx::query_as(
        "SELECT id, name, email, phone, status, niches, service_cities, created_at
           FROM dispatch_contractors
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_optional(&s.db)
    .await?;
    let row = row.ok_or_else(|| AppError::NotFound(format!("subcontractor {id}")))?;

    let (_, stats) = service::contractor_history(&s.db, tenant, id, 1).await?;
    let mut view = service::contractor_view(&row);
    if let Some(obj) = view.as_object_mut() {
        obj.insert("stats".to_string(), stats);
    }
    Ok(Json(json!({ "contractor": view })))
}

/// `GET /api/v1/contractors/:id/jobs` — THAT subcontractor's work history: the jobs they were given,
/// newest first, in the same shape as the job screen. `limit` (1-100, default 50) bounds the page.
pub async fn contractor_jobs(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let exists: Option<(Uuid,)> =
        sqlx::query_as("SELECT id FROM dispatch_contractors WHERE tenant_id = $1 AND id = $2")
            .bind(tenant)
            .bind(id)
            .fetch_optional(&s.db)
            .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("subcontractor {id}")));
    }

    let limit = q
        .get("limit")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(50);
    let (jobs, stats) = service::contractor_history(&s.db, tenant, id, limit).await?;
    Ok(Json(json!({
        "jobs": jobs,
        "count": jobs.len(),
        "stats": stats,
    })))
}

/// `POST /api/v1/contractors` — add a subcontractor.
#[derive(Debug, Deserialize)]
pub struct ContractorBody {
    pub name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub niches: Option<Vec<String>>,
    /// The cities this subcontractor serves. Leave it out (or empty) and they serve EVERYWHERE —
    /// the same meaning the column has in the database, so the API never quietly narrows an area.
    pub service_cities: Option<Vec<String>>,
}

pub async fn create_contractor(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<ContractorBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    // trimmed, empties dropped, de-duplicated — an empty list still means EVERYWHERE
    let service_cities: Vec<String> = {
        let mut seen: Vec<String> = Vec::new();
        for c in body.service_cities.clone().unwrap_or_default() {
            let t = c.trim().to_string();
            if !t.is_empty() && !seen.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                seen.push(t);
            }
        }
        seen
    };
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            AppError::Validation("name is required — who this subcontractor is.".into())
        })?
        .to_string();
    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_lowercase();
    let phone = body
        .phone
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let niches: Vec<String> = body
        .niches
        .unwrap_or_default()
        .into_iter()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();

    let row: service::ContractorRow = sqlx::query_as(
        "INSERT INTO dispatch_contractors (id, tenant_id, name, email, phone, niches, service_cities)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING id, name, email, phone, status, niches, service_cities, created_at",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(&name)
    .bind(&email)
    .bind(&phone)
    .bind(&niches)
    .bind(&service_cities)
    .fetch_one(&s.db)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(d) if d.constraint().is_some() => AppError::Duplicate(format!(
            "a subcontractor with the address {email} already exists"
        )),
        other => AppError::Database(other),
    })?;

    Ok(Json(
        json!({ "contractor": service::contractor_view(&row) }),
    ))
}

// -------------------------------------------------------------------------------------------------
// THE SUBCONTRACTOR'S PORTAL — the token rides a HEADER, never a URL (kanban t_e5e36ed6)
// -------------------------------------------------------------------------------------------------
//
// A subcontractor is not a CoreSwift user and never signs in. One link, minted when the job is sent
// to them, scoped to THAT job and THAT subcontractor. The browser keeps the token in the URL
// fragment and sends it in `x-dispatch-token` on every call, so it never appears in a request line,
// an access log or a referrer.
//
// WHAT THEY SEE BEFORE THEY ACCEPT: the work type, the city, the ZIP, the time and the pay — never
// the customer's name or the street address. Once a job is offered to several subcontractors, all
// of them would otherwise see a customer's front door. The full name and address appear the moment
// they accept.

/// The header the portal page sends its token in.
pub const PORTAL_TOKEN_HEADER: &str = "x-dispatch-token";

fn portal_token(headers: &axum::http::HeaderMap) -> Result<String, AppError> {
    headers
        .get(PORTAL_TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::NotFound("this link is no longer valid".into()))
}

/// Resolve the token to its job, refusing a link whose job no longer names that subcontractor.
async fn portal_context(
    s: &crate::AppState,
    headers: &axum::http::HeaderMap,
) -> Result<(service::PortalLink, Value), AppError> {
    let token = portal_token(headers)?;
    let link = service::resolve_portal_link(&s.db, &token).await?;
    let job = service::load_job(&s.db, link.tenant_id, link.job_id)
        .await?
        .ok_or_else(|| AppError::NotFound("this link is no longer valid".into()))?;
    let named = job
        .get("subcontractor_id")
        .and_then(|v| v.as_str())
        .and_then(|v| Uuid::parse_str(v).ok());
    // Either the job already names this subcontractor, or they hold a live OFFER on it (a job
    // offered to several at once names nobody until one of them accepts).
    if named != Some(link.contractor_id)
        && !service::has_open_offer(&s.db, link.tenant_id, link.job_id, link.contractor_id)
            .await
            .unwrap_or(false)
    {
        return Err(AppError::NotFound("this link is no longer valid".into()));
    }
    Ok((link, job))
}

/// What the subcontractor may see. Before they accept: the city, the ZIP, the time, the work type
/// and the pay. After they accept: the customer's name and phone and the full address.
fn portal_view(job: &Value, accepted: bool) -> Value {
    let loc = job.get("location").cloned().unwrap_or_else(|| json!({}));
    let mut out = json!({
        "id": job.get("id"),
        "status": job.get("status"),
        "niche": job.get("niche"),
        "scheduled_at": job.get("scheduled_at"),
        "pay_cents": job.get("pay_cents"),
        "accept_by": job.get("accept_by"),
        "acceptance_overdue": job.get("acceptance_overdue"),
        "paid": job.get("paid"),
        // PREPAY (David 2026-12-31): BEFORE they accept, the subcontractor must know whether there
        // is money to collect at the door — that is part of deciding whether to take the work. So
        // the flag and the amount are visible pre-accept (the AMOUNT they will be paid is `pay_cents`,
        // which is here too; this is what the CUSTOMER paid).
        "prepaid": job.get("prepaid"),
        "prepaid_cents": job.get("prepaid_cents"),
        "collect_at_door": !job.get("prepaid").and_then(|v| v.as_bool()).unwrap_or(false),
        "payout": job.get("payout"),
        "proof": job.get("proof"),
        "city": loc.get("city"),
        "state": loc.get("state"),
        "zip": loc.get("zip"),
        "address_visible": accepted,
    });
    if accepted {
        out["customer"] = job.get("customer").cloned().unwrap_or(Value::Null);
        out["location"] = loc;
    }
    out
}

/// `GET /api/public/dispatch/portal` — the job card. `x-dispatch-token` names the job.
pub async fn portal_job(
    State(s): State<crate::AppState>,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    let (link, job) = portal_context(&s, &headers).await?;
    let contractor: Option<String> = sqlx::query_scalar(
        "SELECT name FROM dispatch_contractors WHERE id = $1 AND tenant_id = $2",
    )
    .bind(link.contractor_id)
    .bind(link.tenant_id)
    .fetch_optional(&s.db)
    .await?;
    let accepted = !matches!(
        job.get("status").and_then(|v| v.as_str()).unwrap_or(""),
        "booked" | "assigned"
    );
    Ok(Json(json!({
        "job": portal_view(&job, accepted),
        "subcontractor": contractor,
    })))
}

async fn portal_move(
    s: &crate::AppState,
    headers: &axum::http::HeaderMap,
    action: &str,
    to: &str,
    metadata: Value,
) -> Result<Value, AppError> {
    let (link, _) = portal_context(s, headers).await?;
    let (job, from) = service::move_job(
        &s.db,
        link.tenant_id,
        link.job_id,
        action,
        None,
        None,
        metadata,
    )
    .await?;
    service::emit_status_changed(&s.db, link.tenant_id, &job, &from, to).await;
    Ok(portal_view(&job, true))
}

/// `POST /api/public/dispatch/portal/accept` — the subcontractor takes the job.
pub async fn portal_accept(
    State(s): State<crate::AppState>,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    // THE ATOMIC CLAIM: when a job is offered to several subcontractors, two of them can press
    // this at the same instant. The job row is locked and the claimer's own offer is taken inside
    // one transaction, so exactly one wins; the other is answered 409 with a plain sentence and
    // their link is revoked in the same breath (see `service::claim_offer`).
    let (link, _) = portal_context(&s, &headers).await?;
    let job = service::claim_offer(&s.db, link.tenant_id, link.job_id, link.contractor_id).await?;
    service::emit_status_changed(&s.db, link.tenant_id, &job, "assigned", "accepted").await;
    Ok(Json(json!({ "job": portal_view(&job, true) })))
}

/// `POST /api/public/dispatch/portal/en-route` — on the way.
pub async fn portal_en_route(
    State(s): State<crate::AppState>,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    let job = portal_move(
        &s,
        &headers,
        "en_route",
        "en_route",
        json!({ "via": "portal" }),
    )
    .await?;
    Ok(Json(json!({ "job": job })))
}

/// `POST /api/public/dispatch/portal/start` — started on site. The GPS the browser sends is kept on
/// the move (the on-site check is judged against it).
pub async fn portal_start(
    State(s): State<crate::AppState>,
    headers: axum::http::HeaderMap,
    body: Option<Json<StartBody>>,
) -> ApiResult<Json<Value>> {
    let gps = body.and_then(|Json(b)| b.gps).unwrap_or(Value::Null);
    portal_move(
        &s,
        &headers,
        "start",
        "in_progress",
        json!({ "via": "portal", "gps": gps }),
    )
    .await?;
    // GATE 2 from the subcontractor's own phone: measured, flagged, and never blocked.
    let (link, _) = portal_context(&s, &headers).await?;
    let (miles, flagged) =
        service::record_start_gps(&s.db, link.tenant_id, link.job_id, &gps).await?;
    let job = service::load_job(&s.db, link.tenant_id, link.job_id)
        .await?
        .ok_or_else(|| AppError::NotFound("this link is no longer valid".into()))?;
    Ok(Json(json!({
        "job": portal_view(&job, true),
        "start_gps_miles": miles,
        "start_gps_flagged": flagged,
    })))
}

/// `POST /api/public/dispatch/portal/proof` — the photos of the work.
pub async fn portal_proof(
    State(s): State<crate::AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<ProofBody>,
) -> ApiResult<Json<Value>> {
    let (link, job) = portal_context(&s, &headers).await?;
    let status = job.get("status").and_then(|v| v.as_str()).unwrap_or("");
    if !matches!(status, "in_progress" | "done") {
        return Err(AppError::Conflict(format!(
            "This job is {status}, so proof cannot be added yet — start the work first."
        )));
    }
    let mut urls: Vec<String> = body.photos.unwrap_or_default();
    if let Some(one) = body.photo_url {
        urls.push(one);
    }
    let urls: Vec<String> = urls
        .into_iter()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty() && u.len() <= 2000)
        .collect();
    if urls.is_empty() {
        return Err(AppError::Validation(
            "send at least one photo: photo_url, or photos: [url, ...].".into(),
        ));
    }
    let added = service::store_proof(
        &s.db,
        link.tenant_id,
        link.job_id,
        &urls,
        body.gps.as_ref().unwrap_or(&Value::Null),
        None,
    )
    .await?;
    let job = service::load_job(&s.db, link.tenant_id, link.job_id)
        .await?
        .ok_or_else(|| AppError::NotFound("this link is no longer valid".into()))?;
    Ok(Json(
        json!({ "job": portal_view(&job, true), "added": added }),
    ))
}

/// `POST /api/public/dispatch/portal/complete` — the work is done. Refused with no proof on file,
/// exactly like the owner's door. `done` is NOT paid: the payout is the owner's step.
pub async fn portal_complete(
    State(s): State<crate::AppState>,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    let (link, job) = portal_context(&s, &headers).await?;
    let status = job.get("status").and_then(|v| v.as_str()).unwrap_or("");
    let photos = service::proof_count(&s.db, link.tenant_id, link.job_id).await?;
    if status == "in_progress" && photos == 0 {
        return Err(AppError::Conflict(
            "Add the before/after photos before marking the work done.".into(),
        ));
    }
    if status == "in_progress" {
        let open = service::open_checklist_items(job.get("checklist").unwrap_or(&Value::Null));
        if open > 0 {
            return Err(AppError::Conflict(format!(
                "There are still {open} checklist item(s) to tick off before the work can be marked done."
            )));
        }
    }
    let job = portal_move(
        &s,
        &headers,
        "complete",
        "done",
        json!({ "via": "portal", "proof_photos": photos }),
    )
    .await?;
    service::start_signoff_hold(&s.db, link.tenant_id, link.job_id).await?;
    Ok(Json(json!({ "job": job })))
}

/// `POST /api/public/dispatch/portal/checklist` — the subcontractor ticks off one mandatory item.
#[derive(Debug, Deserialize)]
pub struct ChecklistBody {
    pub index: Option<usize>,
}

pub async fn portal_checklist(
    State(s): State<crate::AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<ChecklistBody>,
) -> ApiResult<Json<Value>> {
    let (link, _) = portal_context(&s, &headers).await?;
    let index = body.index.ok_or_else(|| {
        AppError::Validation("index is required — which checklist item is being ticked off.".into())
    })?;
    let remaining = service::mark_checklist_item(&s.db, link.tenant_id, link.job_id, index).await?;
    let job = service::load_job(&s.db, link.tenant_id, link.job_id)
        .await?
        .ok_or_else(|| AppError::NotFound("this link is no longer valid".into()))?;
    Ok(Json(
        json!({ "job": portal_view(&job, true), "remaining": remaining }),
    ))
}

/// `POST /api/v1/jobs/:id/offer-to-all` — offer ONE job to several subcontractors at once. Each
/// gets their own link and their own offer row; the FIRST to accept gets the job and every other
/// offer closes at that instant (`service::claim_offer`). A job offered this way names nobody until
/// somebody accepts, which is why the portal card hides the customer and the address until then.
#[derive(Debug, Deserialize)]
pub struct OfferBody {
    /// Who to offer it to. Omitted = every active subcontractor whose niches include the job's.
    pub contractor_ids: Option<Vec<String>>,
    /// How long the offers stay open. Omitted = the account's own acceptance minutes.
    pub minutes: Option<i64>,
}

pub async fn offer_to_all(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(body): Json<OfferBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

    let row =
        sqlx::query("SELECT status, niche FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&s.db)
            .await?;
    let row = row.ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    let status: String = row.get("status");
    let niche: String = row.get("niche");
    if status != "booked" {
        return Err(AppError::Conflict(format!(
            "This job is {status}, so it cannot be offered — a job can be offered while nobody has been sent it."
        )));
    }

    let minutes = body
        .minutes
        .map(|m| m.clamp(service::MIN_ACCEPT_MINUTES, service::MAX_ACCEPT_MINUTES))
        .unwrap_or_else(|| service::DispatchSettings::default().accept_minutes);
    let minutes = if body.minutes.is_some() {
        minutes
    } else {
        service::read_settings(&s.db, tenant).await.accept_minutes
    };

    let candidates: Vec<(Uuid, String)> = match body.contractor_ids.as_ref() {
        Some(list) => {
            let mut out = Vec::new();
            for raw in list {
                let cid = Uuid::parse_str(raw.trim())
                    .map_err(|_| AppError::Validation("contractor_ids must be ids".into()))?;
                service::owned_contractor(&s.db, tenant, cid).await?;
                let name: Option<String> = sqlx::query_scalar(
                    "SELECT name FROM dispatch_contractors WHERE id = $1 AND tenant_id = $2",
                )
                .bind(cid)
                .bind(tenant)
                .fetch_optional(&s.db)
                .await?;
                out.push((cid, name.unwrap_or_default()));
            }
            out
        }
        None => {
            // ZIP -> CITY ROUTING (David 2026-12-31): the candidates are the people who SERVE this
            // job's city. A job with no city, or a subcontractor with no service area, matches —
            // nobody loses work because the account has not narrowed their area yet.
            let city: Option<String> = sqlx::query_scalar(
                "SELECT NULLIF(location->>'city', '') FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2",
            )
            .bind(id)
            .bind(tenant)
            .fetch_optional(&s.db)
            .await?
            .flatten();
            let pool: Vec<(Uuid, String, Vec<String>)> = sqlx::query_as(
                "SELECT id, name, service_cities FROM dispatch_contractors
              WHERE tenant_id = $1 AND status = 'active'
                AND ($2 = '' OR $2 = ANY(niches))
              ORDER BY name",
            )
            .bind(tenant)
            .bind(&niche)
            .fetch_all(&s.db)
            .await?;
            let before = pool.len();
            let narrowed: Vec<(Uuid, String)> = pool
                .into_iter()
                .filter(|(_, _, cities)| service::serves_city(cities, city.as_deref()))
                .map(|(cid, name, _)| (cid, name))
                .collect();
            if narrowed.is_empty() && before > 0 {
                // HONEST REFUSAL: there are subcontractors for this work, but none of them serves
                // this city. Saying "add a subcontractor" would send the owner looking in the
                // wrong place, so the message names the city.
                return Err(AppError::Validation(format!(
                    "Nobody covers {} yet — the subcontractors for this work serve other cities.\n\
                     Add {} to a subcontractor's service area, or offer the job to someone yourself.",
                    city.clone().unwrap_or_else(|| "this area".into()),
                    city.clone().unwrap_or_else(|| "this area".into()),
                )));
            }
            narrowed
        }
    };
    if candidates.is_empty() {
        return Err(AppError::Validation(
            "Nobody to offer this job to — add a subcontractor for this work first.".into(),
        ));
    }

    let mut offers = Vec::new();
    for (cid, name) in &candidates {
        let token = service::create_offer(&s.db, tenant, id, *cid, minutes).await?;
        offers.push(json!({ "contractor_id": cid, "name": name, "portal_token": token }));
    }

    let (job, from) = service::move_job(
        &s.db,
        tenant,
        id,
        "assign",
        None,
        actor_of(&c),
        json!({ "offer_to": candidates.len() }),
    )
    .await?;
    service::emit_status_changed(&s.db, tenant, &job, &from, "assigned").await;

    Ok(Json(json!({
        "job": job,
        "offers": offers,
        "minutes": minutes,
    })))
}

// -------------------------------------------------------------------------------------------------
// THE CUSTOMER'S SIGN-OFF — the second voice before money moves (kanban t_e5e36ed6)
// -------------------------------------------------------------------------------------------------
//
// Minted when the work is marked done, sent by the owner, good for 30 days: the customer rates the
// work and either signs it off or reports a problem. A clean sign-off lets the payout go; a
// reported problem HOLDS it for the owner. If they never answer, the 72-hour release pays the
// subcontractor automatically — nobody is left unpaid because a customer went quiet.

fn signoff_token(headers: &axum::http::HeaderMap) -> Result<String, AppError> {
    portal_token(headers)
}

/// `GET /api/public/dispatch/signoff` — the work the customer is being asked about. `x-dispatch-token`
/// names the job.
pub async fn signoff_job(
    State(s): State<crate::AppState>,
    headers: axum::http::HeaderMap,
) -> ApiResult<Json<Value>> {
    let token = signoff_token(&headers)?;
    let link = service::resolve_signoff_link(&s.db, &token).await?;
    let job = service::load_job(&s.db, link.tenant_id, link.job_id)
        .await?
        .ok_or_else(|| AppError::NotFound("this link is no longer valid".into()))?;
    let sub: Option<String> = sqlx::query_scalar(
        "SELECT c.name FROM dispatch_contractors c
           JOIN dispatch_jobs j ON j.subcontractor_id = c.id AND j.tenant_id = c.tenant_id
          WHERE j.id = $1 AND j.tenant_id = $2",
    )
    .bind(link.job_id)
    .bind(link.tenant_id)
    .fetch_optional(&s.db)
    .await?;
    Ok(Json(json!({
        "job": {
            "status": job.get("status"),
            "niche": job.get("niche"),
            "scheduled_at": job.get("scheduled_at"),
            "customer": job.get("customer"),
            "location": job.get("location"),
            "proof": job.get("proof"),
            "signoff_at": job.get("signoff_at"),
            "signoff_rating": job.get("signoff_rating"),
            "signoff_problem": job.get("signoff_problem"),
        },
        "subcontractor": sub,
    })))
}

/// `POST /api/public/dispatch/signoff` — the customer's answer. `problem` (a sentence) HOLDS the
/// payout; no problem and the payout can go.
#[derive(Debug, Deserialize)]
pub struct SignoffBody {
    pub rating: Option<i16>,
    pub problem: Option<String>,
    pub comment: Option<String>,
}

pub async fn signoff_submit(
    State(s): State<crate::AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<SignoffBody>,
) -> ApiResult<Json<Value>> {
    let token = signoff_token(&headers)?;
    let link = service::resolve_signoff_link(&s.db, &token).await?;
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM dispatch_jobs WHERE id = $1 AND tenant_id = $2")
            .bind(link.job_id)
            .bind(link.tenant_id)
            .fetch_optional(&s.db)
            .await?;
    let status = status.ok_or_else(|| AppError::NotFound("this link is no longer valid".into()))?;
    if !matches!(status.as_str(), "done" | "paid") {
        return Err(AppError::Conflict(format!(
            "This job is {status}, so there is nothing to sign off yet."
        )));
    }
    let problem = body
        .problem
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match body.comment.as_deref().map(str::trim) {
            Some(c) if !c.is_empty() => format!("{p} — {c}"),
            _ => p.to_string(),
        });
    service::record_signoff(
        &s.db,
        link.tenant_id,
        link.job_id,
        body.rating,
        problem.as_deref(),
    )
    .await?;
    Ok(Json(json!({
        "received": true,
        "problem": problem,
        "message": if problem.is_some() {
            "Thank you — we have passed this to the business and payment is on hold until they answer."
        } else {
            "Thank you — the work is signed off."
        },
    })))
}

// -------------------------------------------------------------------------------------------------
// PER-CALENDAR PRICING MODE + THE CALCULATOR (kanban t_e5e36ed6, David 2026-12-31)
// -------------------------------------------------------------------------------------------------
//
// One owner decision per booking calendar: how that calendar prices a job — `fixed_bands`,
// `computed` or `bundles` (the arithmetic is `crate::booking::calculator`, one place for the
// console, the key door, the public calculator and the job door's re-check).
//
// The console (/api/dispatch/pricing/*) and the issued-key door (/api/v1/dispatch/pricing/*) are
// the SAME handlers, so the screen can never do something the API cannot, or the reverse.

fn pricing_modes_doc() -> Value {
    json!([
        { "key": "fixed_bands", "label": "Fixed bands", "description": "A price for each size: 1-2 rooms $99, 3-5 rooms $149, 6 or more $199." },
        { "key": "computed", "label": "Computed", "description": "A base price plus a rate per unit, with optional extras: $49 + $25 a room, inside the fridge $15." },
        { "key": "bundles", "label": "Bundles", "description": "A fixed-price package list the customer chooses from: Standard $129, Deep $249." }
    ])
}

/// `GET .../dispatch/pricing` — every active calendar of this workspace and the pricing mode the
/// owner set on it (mode null = no calculator on that calendar yet).
pub async fn list_pricing_calendars(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let mut conn = s.db.acquire().await?;
    let rows = crate::booking::service::pricing_calendars(&mut conn, tenant)
        .await
        .map_err(booking_err)?;
    drop(conn);
    let calendars: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "slug": r.slug,
                "mode": r.mode,
                "configured": r.mode.is_some(),
                "config": r.config,
            })
        })
        .collect();
    Ok(Json(json!({
        "calendars": calendars,
        "purpose": "How each booking calendar prices a job. One mode per calendar: fixed bands, computed, or bundles.",
    })))
}

/// `GET .../dispatch/pricing/:calendar_id` — one calendar's pricing and the questions its mode asks.
pub async fn get_pricing(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(calendar_id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let mut conn = s.db.acquire().await?;
    let cal = crate::booking::service::calendar_for_tenant(&mut conn, calendar_id, tenant)
        .await
        .map_err(booking_err)?;
    let row = crate::booking::service::get_calendar_pricing(&mut conn, tenant, calendar_id)
        .await
        .map_err(booking_err)?;
    drop(conn);
    Ok(Json(match row {
        Some(p) => json!({
            "calendar": { "id": cal.id, "name": cal.name, "slug": cal.slug },
            "configured": true,
            "mode": p.mode,
            "config": p.config,
            "questions": crate::booking::calculator::questions(&p.mode, &p.config),
            "modes": pricing_modes_doc(),
            "updated_at": p.updated_at,
        }),
        None => json!({
            "calendar": { "id": cal.id, "name": cal.name, "slug": cal.slug },
            "configured": false,
            "mode": Value::Null,
            "config": Value::Null,
            "questions": Value::Null,
            "modes": pricing_modes_doc(),
        }),
    }))
}

/// `PUT .../dispatch/pricing/:calendar_id` — the owner chooses the mode and its numbers. The
/// config is checked here with the same validator the calculator prices with, so a saved mode is
/// always one that can answer.
#[derive(Debug, Deserialize)]
pub struct PricingBody {
    pub mode: String,
    #[serde(default)]
    pub config: Value,
}

pub async fn put_pricing(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(calendar_id): Path<Uuid>,
    Json(body): Json<PricingBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let mut conn = s.db.acquire().await?;
    // The calendar must belong to this workspace — a pricing row can never be hung on a
    // calendar the caller cannot see.
    crate::booking::service::calendar_for_tenant(&mut conn, calendar_id, tenant)
        .await
        .map_err(booking_err)?;
    let config = crate::booking::calculator::validate(&body.mode, &body.config)
        .map_err(AppError::Validation)?;
    let saved = crate::booking::service::save_calendar_pricing(
        &mut conn,
        tenant,
        calendar_id,
        &body.mode,
        &config,
    )
    .await
    .map_err(booking_err)?;
    drop(conn);
    Ok(Json(json!({
        "configured": true,
        "calendar_id": saved.calendar_id,
        "mode": saved.mode,
        "config": saved.config,
        "questions": crate::booking::calculator::questions(&saved.mode, &saved.config),
        "updated_at": saved.updated_at,
    })))
}

/// `DELETE .../dispatch/pricing/:calendar_id` — the owner turns the calculator off for a calendar.
/// The booking page then offers no instant price (the job doors are untouched).
pub async fn delete_pricing(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(calendar_id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let mut conn = s.db.acquire().await?;
    crate::booking::service::calendar_for_tenant(&mut conn, calendar_id, tenant)
        .await
        .map_err(booking_err)?;
    let removed = crate::booking::service::delete_calendar_pricing(&mut conn, tenant, calendar_id)
        .await
        .map_err(booking_err)?;
    drop(conn);
    Ok(Json(json!({
        "removed": removed,
        "message": if removed {
            "The calculator is off for this calendar."
        } else {
            "This calendar had no calculator to remove."
        },
    })))
}

/// `POST .../dispatch/pricing/:calendar_id/quote` — the owner's own preview of the calculator:
/// the same arithmetic the public page would return, on the same config.
#[derive(Debug, Deserialize)]
pub struct QuoteBody {
    #[serde(default)]
    pub answers: crate::booking::calculator::Answers,
}

pub async fn quote_pricing(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(calendar_id): Path<Uuid>,
    Json(body): Json<QuoteBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let mut conn = s.db.acquire().await?;
    crate::booking::service::calendar_for_tenant(&mut conn, calendar_id, tenant)
        .await
        .map_err(booking_err)?;
    let row = crate::booking::service::get_calendar_pricing(&mut conn, tenant, calendar_id)
        .await
        .map_err(booking_err)?;
    drop(conn);
    let Some(row) = row else {
        return Err(AppError::Conflict(
            "This calendar has no price calculator set up yet — choose a mode first.".into(),
        ));
    };
    let priced = crate::booking::calculator::price(&row.mode, &row.config, &body.answers)
        .map_err(AppError::Validation)?;
    Ok(Json(json!({
        "calendar_id": calendar_id,
        "mode": row.mode,
        "answers": body.answers,
        "price_cents": priced.price_cents,
        "label": priced.label,
        "breakdown": priced.breakdown,
    })))
}
