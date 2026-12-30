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

    let location = body.location.unwrap_or_else(|| json!({}));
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

    let new_id = Uuid::new_v4();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO dispatch_jobs (id, tenant_id, booking_id, customer, niche, scheduled_at, location)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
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
    Ok(Json(json!({ "job": job })))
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
    let (job, from) = service::move_job(
        &s.db,
        tenant,
        id,
        "start",
        None,
        actor_of(&c),
        json!({ "gps": gps }),
    )
    .await?;
    service::emit_status_changed(&s.db, tenant, &job, &from, "in_progress").await;
    Ok(Json(json!({ "job": job })))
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

    for url in &urls {
        sqlx::query(
            "INSERT INTO dispatch_job_proof (id, tenant_id, job_id, photo_url, gps, submitted_by)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(id)
        .bind(url)
        .bind(&body.gps)
        .bind(actor_of(&c))
        .execute(&s.db)
        .await?;
    }

    let job = service::load_job(&s.db, tenant, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("job {id}")))?;
    Ok(Json(json!({ "job": job, "added": urls.len() })))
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

    let photos: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM dispatch_job_proof WHERE tenant_id = $1 AND job_id = $2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_one(&s.db)
    .await?;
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

    let rows = sqlx::query(
        "SELECT id, name, email, phone, status, niches, created_at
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

/// `POST /api/v1/contractors` — add a subcontractor.
#[derive(Debug, Deserialize)]
pub struct ContractorBody {
    pub name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub niches: Option<Vec<String>>,
}

pub async fn create_contractor(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<ContractorBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    service::require_enabled(&s.db, tenant).await?;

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

    let row = sqlx::query(
        "INSERT INTO dispatch_contractors (id, tenant_id, name, email, phone, niches)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id, name, email, phone, status, niches, created_at",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(&name)
    .bind(&email)
    .bind(&phone)
    .bind(&niches)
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
