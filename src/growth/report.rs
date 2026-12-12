//! 12. Pipeline revenue forecasting, and 13. the client monthly report.
//!
//! Both are READ-ONLY derivations of rows the workspace already holds: no number here is typed by
//! hand, and every rate that drives a forecast is returned beside the sample it was computed from,
//! so the assumptions are visible on the screen rather than buried in a percentage.

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Path, Query, State},
    response::IntoResponse,
    Json,
};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

fn tenant_of(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

#[derive(Debug, Deserialize)]
pub struct ForecastParams {
    pub pipeline_id: Uuid,
}

#[derive(sqlx::FromRow)]
struct StageRow {
    id: Uuid,
    name: String,
    position: i32,
    probability: i32,
    open_count: i64,
    open_value: f64,
    won_ever: i64,
    lost_ever: i64,
    closed_here: i64,
}

pub async fn forecast(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(q): Query<ForecastParams>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let pipeline: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM pipelines WHERE id = $1 AND tenant_id = $2")
            .bind(q.pipeline_id)
            .bind(tenant)
            .fetch_optional(&state.db)
            .await?;
    let (pipeline_id, pipeline_name) =
        pipeline.ok_or_else(|| AppError::NotFound("Pipeline not found".to_string()))?;

    let stages = sqlx::query_as::<_, StageRow>(
        "SELECT s.id, s.name, s.position, COALESCE(s.probability, 0) AS probability,
                (SELECT count(*) FROM opportunities o
                  WHERE o.pipeline_id = s.pipeline_id AND o.stage_id = s.id AND o.tenant_id = $2
                    AND o.is_won = false AND o.is_lost = false) AS open_count,
                (SELECT COALESCE(sum(o.value), 0)::float8 FROM opportunities o
                  WHERE o.pipeline_id = s.pipeline_id AND o.stage_id = s.id AND o.tenant_id = $2
                    AND o.is_won = false AND o.is_lost = false) AS open_value,
                (SELECT count(DISTINCT h.opportunity_id) FROM opportunity_stage_history h
                   JOIN opportunities o2 ON o2.id = h.opportunity_id AND o2.tenant_id = $2
                  WHERE h.to_stage_id = s.id AND o2.is_won = true) AS won_ever,
                (SELECT count(DISTINCT h.opportunity_id) FROM opportunity_stage_history h
                   JOIN opportunities o2 ON o2.id = h.opportunity_id AND o2.tenant_id = $2
                  WHERE h.to_stage_id = s.id AND o2.is_lost = true) AS lost_ever,
                (SELECT count(*) FROM opportunities o3
                  WHERE o3.stage_id = s.id AND o3.tenant_id = $2
                    AND (o3.is_won = true OR o3.is_lost = true)) AS closed_here
         FROM pipeline_stages s
         JOIN pipelines p ON p.id = s.pipeline_id
         WHERE p.id = $1 AND p.tenant_id = $2
         ORDER BY s.position",
    )
    .bind(pipeline_id)
    .bind(tenant)
    .fetch_all(&state.db)
    .await?;

    let mut rows = Vec::new();
    let mut total_open = 0.0f64;
    let mut total_expected = 0.0f64;
    for s in stages {
        let decisions = s.won_ever + s.lost_ever;
        let (win_rate, basis) = if decisions > 0 {
            (
                (s.won_ever as f64) / (decisions as f64),
                format!(
                    "history: {} won of {} closed deals that reached this stage",
                    s.won_ever, decisions
                ),
            )
        } else {
            (
                (s.probability.max(0) as f64) / 100.0,
                format!(
                    "fallback: no closed deal has reached this stage, so the stage's own {}% is used",
                    s.probability
                ),
            )
        };
        let expected = s.open_value * win_rate;
        total_open += s.open_value;
        total_expected += expected;
        rows.push(json!({
            "stage_id": s.id,
            "stage": s.name,
            "position": s.position,
            "open_deals": s.open_count,
            "open_value": round2(s.open_value),
            "historical_win_rate": round4(win_rate),
            "won_sample": s.won_ever,
            "lost_sample": s.lost_ever,
            "closed_at_or_past_stage": s.closed_here,
            "expected_value": round2(expected),
            "basis": basis,
        }));
    }

    Ok(Json(json!({
        "pipeline_id": pipeline_id,
        "pipeline": pipeline_name,
        "currency": "the deals' own currency",
        "stages": rows,
        "totals": {
            "open_value": round2(total_open),
            "expected_value": round2(total_expected),
        },
        "assumptions": {
            "method": "open value in each stage x that stage's historical win rate",
            "win_rate": "deals that ever reached the stage and closed won, over those that closed won or lost",
            "fallback": "a stage with no closed history uses its own probability",
            "excluded": "deals marked won or lost are not counted as open",
        }
    })))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

// ── 13. client monthly report ────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct ReportParams {
    pub month: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct Company {
    pub id: Uuid,
    pub name: String,
    pub phone: Option<String>,
    pub industry: Option<String>,
}

fn month_window(month: Option<&str>) -> Result<(String, NaiveDate, NaiveDate), AppError> {
    let month = match month {
        None | Some("") => {
            let now = Utc::now();
            format!("{:04}-{:02}", now.year(), now.month())
        }
        Some(m) => {
            let parts: Vec<&str> = m.split('-').collect();
            if parts.len() != 2 {
                return Err(AppError::Validation("month must look like 2026-12".into()));
            }
            let y: i32 = parts[0]
                .parse()
                .map_err(|_| AppError::Validation("month must look like 2026-12".into()))?;
            let mo: u32 = parts[1]
                .parse()
                .map_err(|_| AppError::Validation("month must look like 2026-12".into()))?;
            if !(1..=12).contains(&mo) {
                return Err(AppError::Validation("month must look like 2026-12".into()));
            }
            format!("{y:04}-{mo:02}")
        }
    };
    let start = NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d")
        .map_err(|_| AppError::Validation("month must look like 2026-12".into()))?;
    let end = start
        .checked_add_months(chrono::Months::new(1))
        .ok_or_else(|| AppError::Validation("month is out of range".into()))?;
    Ok((month, start, end))
}

/// Resolve a company id — or a CONTACT id, when the client is a person — to the company the report
/// is about. The portal client screen holds contacts, the console holds companies; both work.
pub async fn resolve_company(
    db: &sqlx::PgPool,
    tenant: Uuid,
    id: Uuid,
) -> Result<Company, AppError> {
    let direct = sqlx::query_as::<_, Company>(
        "SELECT id, name, phone, industry FROM companies WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(db)
    .await?;
    if let Some(c) = direct {
        return Ok(c);
    }
    let via_contact: Option<Uuid> = sqlx::query_scalar(
        "SELECT company_id FROM contacts WHERE id = $1 AND tenant_id = $2 AND company_id IS NOT NULL",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(db)
    .await?
    .flatten();
    let Some(company_id) = via_contact else {
        return Err(AppError::NotFound("Client not found".to_string()));
    };
    sqlx::query_as::<_, Company>(
        "SELECT id, name, phone, industry FROM companies WHERE id = $1 AND tenant_id = $2",
    )
    .bind(company_id)
    .bind(tenant)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError::NotFound("Client not found".to_string()))
}

/// Build the report from rows. Every section names the window it counted, and a section with no
/// data says so instead of printing a zero that reads like a failure.
pub async fn build_report(
    db: &sqlx::PgPool,
    tenant: Uuid,
    company: &Company,
    month: &str,
    start: NaiveDate,
    end: NaiveDate,
) -> Result<Value, AppError> {
    use chrono::TimeZone;
    let start_ts = Utc.from_utc_datetime(&start.and_hms_opt(0, 0, 0).unwrap_or_default());
    let end_ts = Utc.from_utc_datetime(&end.and_hms_opt(0, 0, 0).unwrap_or_default());

    let lead_total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM contacts
         WHERE tenant_id = $1 AND company_id = $2
           AND created_at >= $3 AND created_at < $4",
    )
    .bind(tenant)
    .bind(company.id)
    .bind(start_ts)
    .bind(end_ts)
    .fetch_one(db)
    .await?;
    let by_source: Vec<(String, i64)> = sqlx::query_as(
        "SELECT COALESCE(NULLIF(btrim(source), ''), 'unattributed') AS src, count(*)
         FROM contacts WHERE tenant_id = $1 AND company_id = $2
           AND created_at >= $3 AND created_at < $4
         GROUP BY 1 ORDER BY 2 DESC",
    )
    .bind(tenant)
    .bind(company.id)
    .bind(start_ts)
    .bind(end_ts)
    .fetch_all(db)
    .await?;

    let top_contacts: Vec<(String, Option<String>, i32)> = sqlx::query_as(
        "SELECT concat_ws(' ', first_name, last_name), email, COALESCE(score, 0)
         FROM contacts WHERE tenant_id = $1 AND company_id = $2 AND is_active = true
         ORDER BY COALESCE(score, 0) DESC, created_at DESC LIMIT 5",
    )
    .bind(tenant)
    .bind(company.id)
    .fetch_all(db)
    .await?;

    let top_deals: Vec<(String, f64, String, bool, bool)> = sqlx::query_as(
        "SELECT o.name, COALESCE(o.value, 0)::float8, s.name, o.is_won, o.is_lost
         FROM opportunities o JOIN pipeline_stages s ON s.id = o.stage_id
         WHERE o.tenant_id = $1 AND o.company_id = $2
           AND (o.created_at >= $3 AND o.created_at < $4
                OR o.stage_entered_at >= $3 AND o.stage_entered_at < $4)
         ORDER BY COALESCE(o.value, 0) DESC LIMIT 5",
    )
    .bind(tenant)
    .bind(company.id)
    .bind(start_ts)
    .bind(end_ts)
    .fetch_all(db)
    .await?;

    // Calls are matched on the client's own phone number, digits only, in either direction.
    let (call_total, call_seconds): (i64, i64) = sqlx::query_as(
        "SELECT count(*), COALESCE(sum(duration), 0)::bigint FROM call_logs
         WHERE tenant_id = $1 AND created_at >= $2 AND created_at < $3
           AND NULLIF(regexp_replace(COALESCE($4, ''), '[^0-9]', '', 'g'), '') IS NOT NULL
           AND (regexp_replace(COALESCE(caller_number, ''), '[^0-9]', '', 'g')
                    = regexp_replace($4, '[^0-9]', '', 'g')
                OR regexp_replace(COALESCE(called_number, ''), '[^0-9]', '', 'g')
                    = regexp_replace($4, '[^0-9]', '', 'g'))",
    )
    .bind(tenant)
    .bind(start_ts)
    .bind(end_ts)
    .bind(company.phone.clone())
    .fetch_one(db)
    .await?;

    let reviews_asked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM email_campaign_enrollments e
         JOIN email_campaigns c ON c.id = e.campaign_id
         JOIN contacts ct ON ct.id = e.entity_id AND ct.tenant_id = c.tenant_id
         WHERE c.tenant_id = $1 AND c.review_url IS NOT NULL
           AND ct.company_id = $2
           AND e.started_at >= $3 AND e.started_at < $4",
    )
    .bind(tenant)
    .bind(company.id)
    .bind(start_ts)
    .bind(end_ts)
    .fetch_one(db)
    .await?;

    let leads_by_source: Vec<Value> = by_source
        .into_iter()
        .map(|(src, n)| json!({"source": src, "count": n}))
        .collect();
    let labels = |won: bool, lost: bool| {
        if won {
            "won"
        } else if lost {
            "lost"
        } else {
            "open"
        }
    };

    Ok(json!({
        "client": {"id": company.id, "name": company.name, "industry": company.industry},
        "month": month,
        "window": {"from": start.to_string(), "to": end.to_string()},
        "leads": {
            "total": lead_total,
            "by_source": leads_by_source,
            "note": if lead_total == 0 { "No contact was created for this client in the month." } else { "Contacts created for this client in the month." }
        },
        "calls": {
            "total": call_total,
            "minutes": (call_seconds as f64 / 60.0).round() as i64,
            "note": if company.phone.clone().filter(|p| !p.trim().is_empty()).is_none() {
                "This client has no phone number on the company record, so calls cannot be matched."
            } else { "Calls to or from the client's phone number in the month." }
        },
        "reviews": {
            "asked": reviews_asked,
            "note": if reviews_asked == 0 {
                "No review request was sent for this client's contacts in the month."
            } else { "Review requests sent for this client's contacts in the month." }
        },
        "rankings": {
            "top_deals": top_deals.into_iter().map(|(name, value, stage, won, lost)| json!({
                "deal": name, "value": round2(value), "stage": stage, "status": labels(won, lost)
            })).collect::<Vec<_>>(),
            "top_contacts": top_contacts.into_iter().map(|(name, email, score)| json!({
                "name": name, "email": email, "score": score
            })).collect::<Vec<_>>()
        }
    }))
}

pub async fn client_report(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ReportParams>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let (month, start, end) = month_window(q.month.as_deref())?;
    let company = resolve_company(&state.db, tenant, company_id).await?;
    let report = build_report(&state.db, tenant, &company, &month, start, end).await?;
    Ok(Json(report))
}

#[derive(Debug, Deserialize)]
pub struct ShareRequest {
    pub month: Option<String>,
}

pub async fn share_report(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(company_id): Path<Uuid>,
    Json(req): Json<ShareRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let (month, start, end) = month_window(req.month.as_deref())?;
    let company = resolve_company(&state.db, tenant, company_id).await?;
    let report = build_report(&state.db, tenant, &company, &month, start, end).await?;
    let token = Uuid::new_v4().simple().to_string();
    let stored: String = sqlx::query_scalar(
        "INSERT INTO client_report_shares (id, tenant_id, client_id, month, token, payload)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (tenant_id, client_id, month) DO UPDATE SET
            payload = EXCLUDED.payload, revoked = false, token = client_report_shares.token
         RETURNING token",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(company.id)
    .bind(&month)
    .bind(&token)
    .bind(&report)
    .fetch_one(&state.db)
    .await?;
    Ok(Json(json!({
        "client": company.name,
        "month": month,
        "token": stored,
        "public_path": format!("/api/public/growth/report/{stored}"),
    })))
}

/// Used by the public arm. Returns the stored payload for a live token.
pub async fn report_by_token(db: &sqlx::PgPool, token: &str) -> Result<Option<Value>, AppError> {
    let row: Option<(Value, DateTime<Utc>, String, Uuid)> = sqlx::query_as(
        "SELECT payload, created_at, month, tenant_id FROM client_report_shares
         WHERE token = $1 AND revoked = false",
    )
    .bind(token)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(payload, created_at, month, tenant_id)| {
        // `tenant_id` rides along because the public page derives its powered-by badge from THIS
        // workspace's plan (ARCHITECTURE 4.18) — the token names one tenant, so the page cannot be
        // attributed to another.
        json!({"payload": payload, "created_at": created_at, "month": month, "tenant_id": tenant_id})
    }))
}
