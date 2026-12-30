//! HTTP arms for sponsorships: the console / issued-key surface. Every arm is scoped to the
//! tenant on the credential; the body never chooses the workspace.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Extension, Json,
};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use std::collections::HashMap;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};

use super::service;

type Result<T> = std::result::Result<T, AppError>;

fn tenant_of(c: &Claims) -> Result<Uuid> {
    Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)
}

fn parse_date(raw: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::Validation(format!("{field} must be a date like 2027-01-31")))
}

/// The ad-slot calendars this workspace books sponsorships on (an inventory calendar that carries
/// a sponsor tag) with their placements — the console's record-a-sponsorship pickers.
async fn ad_slot_calendars(s: &crate::AppState, tenant: Uuid) -> Vec<Value> {
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, name, slug FROM booking_calendars \
          WHERE tenant_id = $1 AND kind = 'inventory' \
            AND sponsor_tag IS NOT NULL AND btrim(sponsor_tag) <> '' \
          ORDER BY name",
    )
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    let mut out = Vec::new();
    for (id, name, slug) in rows {
        let (city, city_slug) = service::city_of_calendar(&s.db, tenant, id).await;
        let placements: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT id, name FROM booking_resources WHERE calendar_id = $1 ORDER BY sort_order, name",
        )
        .bind(id)
        .fetch_all(&s.db)
        .await
        .unwrap_or_default();
        out.push(json!({
            "id": id,
            "name": name,
            "slug": slug,
            "city": city,
            "city_slug": city_slug,
            "placements": placements
                .into_iter()
                .map(|(pid, pname)| json!({ "id": pid, "name": pname }))
                .collect::<Vec<_>>(),
        }));
    }
    out
}

/// GET /api/sponsorships?status=&city=&q= — the book (newest first), the report, the cities and
/// the ONE Lapsed Sponsors list.
pub async fn list_sponsorships(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let want_status = q
        .get("status")
        .cloned()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let want_city = q
        .get("city")
        .cloned()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let search = q
        .get("q")
        .cloned()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let rows: Vec<service::Sponsorship> = sqlx::query_as(concat!(
        "SELECT ",
        service::sp_cols!(),
        " FROM sponsorships WHERE tenant_id = $1 ORDER BY COALESCE(end_date, DATE '9999-12-31') DESC, created_at DESC LIMIT 500"
    ))
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;
    // The reminder counters per sponsorship, one query.
    let counts: Vec<(Uuid, String, i64)> = sqlx::query_as(
        "SELECT sponsorship_id, status, count(*) FROM sponsorship_reminders \
          WHERE tenant_id = $1 GROUP BY sponsorship_id, status",
    )
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    let mut per: HashMap<Uuid, (i64, i64, i64, i64)> = HashMap::new();
    for (id, st, n) in counts {
        let e = per.entry(id).or_insert((0, 0, 0, 0));
        match st.as_str() {
            "scheduled" => e.0 += n,
            "sent" => e.1 += n,
            "held" => e.2 += n,
            _ => e.3 += n,
        }
    }
    let mut out = Vec::new();
    for sp in &rows {
        if !want_status.is_empty() && sp.status != want_status {
            continue;
        }
        if !want_city.is_empty() && sp.city.to_lowercase() != want_city {
            continue;
        }
        if !search.is_empty() {
            let hay = format!(
                "{} {} {} {}",
                sp.sponsor_name, sp.sponsor_email, sp.city, sp.placement
            )
            .to_lowercase();
            if !hay.contains(&search) {
                continue;
            }
        }
        let mut v = service::record_json(&s.db, sp).await;
        let (sched, sent, held, other) = per.get(&sp.id).copied().unwrap_or((0, 0, 0, 0));
        if let Some(obj) = v.as_object_mut() {
            obj.insert(
                "reminders".into(),
                json!({ "scheduled": sched, "sent": sent, "held": held, "other": other }),
            );
        }
        out.push(v);
    }
    let report = service::report_for(&s.db, Some(tenant))
        .await
        .map_err(AppError::Internal)?;
    let lapsed_list: Option<(Uuid, String, Option<i32>)> = sqlx::query_as(
        "SELECT id, name, member_count FROM lists \
          WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
    )
    .bind(tenant)
    .bind(service::LAPSED_LIST_NAME)
    .fetch_optional(&s.db)
    .await
    .ok()
    .flatten();
    Ok(Json(json!({
        "sponsorships": out,
        "report": report,
        "lapsed_list": lapsed_list.map(|(id, name, n)| json!({
            "id": id, "name": name, "member_count": n.unwrap_or(0)
        })),
        "calendars": ad_slot_calendars(&s, tenant).await,
    })))
}

/// GET /api/sponsorships/report
pub async fn sponsorship_report(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let rep = service::report_for(&s.db, Some(tenant))
        .await
        .map_err(AppError::Internal)?;
    Ok(Json(json!({ "report": rep })))
}

/// GET /api/sponsorships/:id — the record, its reminders (the record of what was sent or held),
/// and its events.
pub async fn get_sponsorship(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let id =
        Uuid::parse_str(&id).map_err(|_| AppError::NotFound("Sponsorship not found".into()))?;
    let sp: Option<service::Sponsorship> = sqlx::query_as(concat!(
        "SELECT ",
        service::sp_cols!(),
        " FROM sponsorships WHERE id = $1 AND tenant_id = $2"
    ))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&s.db)
    .await
    .map_err(AppError::Database)?;
    let sp = sp.ok_or_else(|| AppError::NotFound("Sponsorship not found".into()))?;
    let reminders: Vec<service::Reminder> = sqlx::query_as(concat!(
        "SELECT ",
        service::rem_cols!(),
        " FROM sponsorship_reminders WHERE sponsorship_id = $1 AND tenant_id = $2 \
          ORDER BY due_date, days_before DESC"
    ))
    .bind(id)
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .map_err(AppError::Database)?;
    let events: Vec<(String, String, Value, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT kind, dedupe_key, detail, created_at FROM sponsorship_events \
          WHERE sponsorship_id = $1 AND tenant_id = $2 ORDER BY created_at DESC LIMIT 100",
    )
    .bind(id)
    .bind(tenant)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();
    let mut v = service::record_json(&s.db, &sp).await;
    if let Some(obj) = v.as_object_mut() {
        obj.insert("reminders".into(), json!(reminders));
        obj.insert(
            "events".into(),
            json!(events
                .into_iter()
                .map(|(kind, key, detail, at)| json!({
                    "kind": kind, "key": key, "detail": detail, "at": at.to_rfc3339()
                }))
                .collect::<Vec<_>>()),
        );
    }
    Ok(Json(json!({ "sponsorship": v })))
}

#[derive(Debug, Deserialize)]
pub struct CreateBody {
    pub calendar_id: Option<String>,
    pub resource_id: Option<String>,
    pub sponsor_email: Option<String>,
    pub sponsor_name: Option<String>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
}

/// POST /api/sponsorships — record a sponsorship by hand. The end date is optional: a record with
/// no end date gets no reminder and no email, and a task is created for David.
pub async fn create_sponsorship(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Json(b): Json<CreateBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let tenant = tenant_of(&c)?;
    let email = b
        .sponsor_email
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty() && e.contains('@'))
        .ok_or_else(|| AppError::Validation("A sponsor email address is required".into()))?
        .to_lowercase();
    let calendar_id = Uuid::parse_str(b.calendar_id.as_deref().unwrap_or(""))
        .map_err(|_| AppError::Validation("Choose the city's calendar".into()))?;
    let resource_id = Uuid::parse_str(b.resource_id.as_deref().unwrap_or(""))
        .map_err(|_| AppError::Validation("Choose the placement".into()))?;
    let cal_ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM booking_calendars WHERE id = $1 AND tenant_id = $2 \
                        AND kind = 'inventory' AND sponsor_tag IS NOT NULL \
                        AND btrim(sponsor_tag) <> '')",
    )
    .bind(calendar_id)
    .bind(tenant)
    .fetch_one(&s.db)
    .await
    .map_err(AppError::Database)?;
    if !cal_ok {
        return Err(AppError::Validation(
            "That calendar is not an ad-slot calendar of this workspace".into(),
        ));
    }
    let start = match b
        .start_date
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(raw) => Some(parse_date(raw, "Start date")?),
        None => None,
    };
    let end = match b
        .end_date
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(raw) => Some(parse_date(raw, "End date")?),
        None => None,
    };
    if let (Some(st), Some(en)) = (start, end) {
        if en < st {
            return Err(AppError::Validation(
                "The end date cannot be before the start date".into(),
            ));
        }
    }
    let sp = service::create_manual(
        &s.db,
        tenant,
        calendar_id,
        resource_id,
        &email,
        b.sponsor_name.as_deref().unwrap_or(""),
        start,
        end,
    )
    .await
    .map_err(AppError::Validation)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "sponsorship": service::record_json(&s.db, &sp).await })),
    ))
}

#[derive(Debug, Deserialize)]
pub struct EndDateBody {
    pub end_date: Option<String>,
}

/// POST /api/sponsorships/:id/end-date — set or move the end date of one record. Its reminders
/// move with it; clearing the date cancels the reminders and asks David for a date.
pub async fn set_end_date(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<String>,
    Json(b): Json<EndDateBody>,
) -> ApiResult<Json<Value>> {
    let tenant = tenant_of(&c)?;
    let id =
        Uuid::parse_str(&id).map_err(|_| AppError::NotFound("Sponsorship not found".into()))?;
    let end = match b
        .end_date
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(raw) => Some(parse_date(raw, "End date")?),
        None => None,
    };
    let sp = service::set_end_date(&s.db, tenant, id, end)
        .await
        .map_err(|e| {
            if e.contains("not found") {
                AppError::NotFound(e.clone())
            } else {
                AppError::Validation(e.clone())
            }
        })?;
    Ok(Json(
        json!({ "sponsorship": service::record_json(&s.db, &sp).await }),
    ))
}

/// POST /api/sponsorships/run-due — the pass the scheduler runs, on demand for this workspace.
/// Refused to a machine key: it sends email to customers (the same door rule as subscriptions).
pub async fn run_due(
    State(s): State<crate::AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    if matches!(c.role.as_str(), "workspace" | "read_only") {
        return Err(AppError::ForbiddenReason(
            "This pass emails customers, so it cannot be called with an API key. Sign in to the console and use the screen instead."
                .to_string(),
        ));
    }
    let tenant = tenant_of(&c)?;
    let rep = service::run_jobs(&s.db, Some(tenant))
        .await
        .map_err(AppError::Internal)?;
    Ok(Json(json!({ "ran": rep })))
}

/// Kept so a future arm can report the ad-slot cities without the book: the cities a workspace
/// books sponsorships in, with their placements.
#[allow(dead_code)]
pub async fn calendars_json(s: &crate::AppState, tenant: Uuid) -> Vec<Value> {
    ad_slot_calendars(s, tenant).await
}

/// Row-shaped helper for the console's list of events: one page of the sponsorship book for a
/// tenant (used by the scheduler's report and by tests).
#[allow(dead_code)]
pub async fn book_len(db: &sqlx::PgPool, tenant: Uuid) -> i64 {
    let row = sqlx::query("SELECT count(*) AS n FROM sponsorships WHERE tenant_id = $1")
        .bind(tenant)
        .fetch_one(db)
        .await;
    match row {
        Ok(r) => r.try_get::<i64, _>("n").unwrap_or(0),
        Err(_) => 0,
    }
}
