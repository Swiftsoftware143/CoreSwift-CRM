//! Opportunities (deals) — repaired against the LIVE `opportunities` schema.
//!
//! The previous version queried `account_id`, `description`, `status` and `is_active`,
//! none of which exist on `opportunities`: every route in this module answered HTTP 500.
//! Live columns: tenant_id, pipeline_id, stage_id, contact_id, company_id, name, value
//! (numeric), currency, probability, expected_close_date, source, notes, metadata,
//! is_won, is_lost, lost_reason, created_at, updated_at.
//!
//! `value` is cast to float8 in every read path: sqlx cannot decode NUMERIC into f64,
//! and the old code swallowed that decode error with `unwrap_or(0.0)` (silently 0 deals).

use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::models::*;
use crate::audit;
use crate::auth::models::Claims;
use crate::errors::{validate_pagination, ApiResult, AppError};
use crate::AppState;

/// Column list for reads: `value::float8` is required for f64 decoding.
///
/// It is exposed as a LITERAL macro (and still as a `const` for `&str` uses), so every statement
/// that projects it is assembled by the COMPILER via `concat!` instead of by `format!` inside a
/// request: gate rule 5d / class 14 — a query must not be BUILT at run time. `concat!` accepts a
/// macro that expands to a literal, so the SQL text a request runs is a constant that a reader of
/// this file can see, and the bytes are identical to what the `const` held before.
macro_rules! opp_cols {
    () => {
        "id, tenant_id, pipeline_id, stage_id, contact_id, company_id, name, \
         notes, value::float8 AS value, currency, probability, expected_close_date, source, metadata, \
         is_won, is_lost, lost_reason, created_at, updated_at, \
         external_ref, owner_id, last_activity_at, stage_entered_at, \
         exchange_rate::float8 AS exchange_rate, rate_date, reporting_currency"
    };
}
pub(crate) use opp_cols;

/// Full opportunity representation used internally.
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct OpportunityFull {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub pipeline_id: Uuid,
    pub stage_id: Uuid,
    pub contact_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    pub name: String,
    pub notes: Option<String>,
    /// `amount` is accepted as a synonym: outside systems call a deal's money an amount.
    #[serde(alias = "amount")]
    pub value: Option<f64>,
    pub currency: Option<String>,
    pub probability: Option<i32>,
    pub expected_close_date: Option<chrono::NaiveDate>,
    pub source: Option<String>,
    pub metadata: Option<serde_json::Value>,
    pub is_won: bool,
    pub is_lost: bool,
    pub lost_reason: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    /// The outside system's identifier for this deal (migration 186). One ref = one deal per
    /// workspace; a re-send updates instead of duplicating. Console-created deals have none.
    pub external_ref: Option<String>,
    pub owner_id: Option<Uuid>,
    /// Last write of ANY kind (note, task, stage, API push). "Rotting" is measured against this.
    pub last_activity_at: chrono::DateTime<chrono::Utc>,
    /// When the deal entered its current stage — the "days in stage" clock.
    pub stage_entered_at: chrono::DateTime<chrono::Utc>,
    /// The rate this deal's value was recorded at, captured when it was written. NULL means no
    /// rate was ever stored for a non-workspace-currency deal: it is reported in its OWN currency
    /// and never folded into another currency's total (David, 2026-11-20).
    pub exchange_rate: Option<f64>,
    pub rate_date: Option<chrono::DateTime<chrono::Utc>>,
    /// The currency the stored rate converts INTO (the workspace's reporting currency at write
    /// time), so a rate is never a number with no destination.
    pub reporting_currency: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateOpportunityRequest {
    pub name: String,
    /// Which stage the deal starts on. Optional for backward compatibility: a client that omits it
    /// gets the pipeline's first stage, which is what every caller got before this field existed.
    /// A stage that belongs to ANOTHER pipeline is refused rather than silently ignored.
    pub stage_id: Option<Uuid>,
    pub contact_id: Option<Uuid>,
    /// Fluid CRM parity: a deal may NAME the person it is about. If `contact_id` is not given and an
    /// email is, the contact is FOUND-OR-CREATED and linked — so a deal never has nobody attached.
    pub contact_name: Option<String>,
    pub contact_email: Option<String>,
    pub contact_phone: Option<String>,
    pub company_id: Option<Uuid>,
    /// A NEW company, NAMED rather than picked. find-or-created the same way the /deals writer does,
    /// so the console's free-text Company box and an outside push that names a company agree on one
    /// row instead of minting a duplicate per spelling.
    pub company_name: Option<String>,
    pub notes: Option<String>,
    /// `amount` is accepted as a synonym: outside systems call a deal's money an amount.
    #[serde(alias = "amount")]
    pub value: Option<f64>,
    pub currency: Option<String>,
    pub probability: Option<i32>,
    pub expected_close_date: Option<chrono::NaiveDate>,
    pub source: Option<String>,
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateOpportunityRequest {
    pub name: Option<String>,
    pub notes: Option<String>,
    pub value: Option<f64>,
    pub currency: Option<String>,
    pub contact_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    pub probability: Option<i32>,
    pub expected_close_date: Option<chrono::NaiveDate>,
    pub metadata: Option<serde_json::Value>,
    pub is_won: Option<bool>,
    pub is_lost: Option<bool>,
    pub lost_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct OppListParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub stage_id: Option<Uuid>,
    pub status: Option<String>,
    pub contact_id: Option<Uuid>,
}

pub async fn list(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(pipeline_id): Path<Uuid>,
    Query(params): Query<OppListParams>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let (page, per_page) = validate_pagination(params.page, params.per_page);
    let offset = (page - 1) * per_page;
    let status = params.status.clone();
    if let Some(s) = status.as_deref() {
        if s != "won" && s != "lost" && s != "open" {
            return Err(AppError::Validation(
                "status must be one of won/lost/open".to_string(),
            ));
        }
    }
    let sql = concat!(
        "SELECT ",
        opp_cols!(),
        " FROM opportunities \
         WHERE pipeline_id = $1 AND tenant_id = $2 \
           AND ($3::uuid IS NULL OR stage_id = $3) \
           AND ($4::uuid IS NULL OR contact_id = $4) \
           AND ($5::text IS NULL \
                OR ($5 = 'won' AND is_won) \
                OR ($5 = 'lost' AND is_lost) \
                OR ($5 = 'open' AND NOT is_won AND NOT is_lost)) \
         ORDER BY created_at DESC LIMIT $6 OFFSET $7"
    );
    let opps = sqlx::query_as::<_, OpportunityFull>(sql)
        .bind(pipeline_id)
        .bind(tenant_id)
        .bind(params.stage_id)
        .bind(params.contact_id)
        .bind(status)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&state.db)
        .await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM opportunities WHERE pipeline_id = $1 AND tenant_id = $2",
    )
    .bind(pipeline_id)
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;
    Ok(Json(
        json!({ "opportunities": opps, "page": page, "per_page": per_page, "total": total }),
    ))
}

pub async fn create(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(pipeline_id): Path<Uuid>,
    Json(req): Json<CreateOpportunityRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    if req.name.is_empty() {
        return Err(AppError::Validation(
            "Opportunity name is required".to_string(),
        ));
    }
    // The pipeline must belong to this tenant (otherwise a deal could be planted in
    // another tenant's pipeline and then vanish from its own board).
    sqlx::query("SELECT 1 FROM pipelines WHERE id = $1 AND tenant_id = $2")
        .bind(pipeline_id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound(format!(
            "Pipeline {} not found",
            pipeline_id
        )))?;

    let first_stage = sqlx::query_as::<_, PipelineStage>(
        "SELECT * FROM pipeline_stages WHERE pipeline_id = $1 ORDER BY position LIMIT 1",
    )
    .bind(pipeline_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::BadRequest("Pipeline has no stages".to_string()))?;

    // Honour an explicit stage, but only one that belongs to THIS pipeline — otherwise a caller could
    // plant a deal on another pipeline's stage (and the board would show it nowhere).
    let start_stage_id = match req.stage_id {
        Some(sid) if sid != first_stage.id => {
            let ok = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM pipeline_stages WHERE id = $1 AND pipeline_id = $2)",
            )
            .bind(sid)
            .bind(pipeline_id)
            .fetch_one(&state.db)
            .await?;
            if !ok {
                return Err(AppError::Validation(format!(
                    "Stage {sid} does not belong to pipeline {pipeline_id}"
                )));
            }
            sid
        }
        _ => first_stage.id,
    };

    // COMPANY — one tenant-scoped resolution for both the deal row and the person it creates. An
    // explicit id must belong to THIS workspace (previously it was bound to the INSERT unchecked, so
    // a foreign uuid could be stored on a deal); a typed name is matched case-insensitively and
    // created only when absent, so the same company is never stored twice.
    let company_id: Option<Uuid> = match (
        req.company_id,
        req.company_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty()),
    ) {
        (Some(cid), _) => {
            let ok = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM companies WHERE id = $1 AND tenant_id = $2)",
            )
            .bind(cid)
            .bind(tenant_id)
            .fetch_one(&state.db)
            .await?;
            if !ok {
                return Err(AppError::NotFound(format!("Company {cid} not found")));
            }
            Some(cid)
        }
        (None, Some(name)) => {
            let existing = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM companies WHERE tenant_id = $1 AND lower(name) = lower($2) LIMIT 1",
            )
            .bind(tenant_id)
            .bind(name)
            .fetch_optional(&state.db)
            .await?;
            Some(match existing {
                Some(id) => id,
                None => {
                    let id = Uuid::new_v4();
                    sqlx::query(
                        "INSERT INTO companies (id, tenant_id, name, created_at, updated_at) \
                         VALUES ($1,$2,$3,NOW(),NOW())",
                    )
                    .bind(id)
                    .bind(tenant_id)
                    .bind(name)
                    .execute(&state.db)
                    .await?;
                    id
                }
            })
        }
        (None, None) => None,
    };

    // MONEY IS AMOUNT + CURRENCY (David, 2026-11-20): this legacy route must not fall back to the
    // column's `DEFAULT 'USD'`, so it resolves the same way the deal writer does.
    let money = crate::deals::fx::quote(&state.db, tenant_id, req.currency.as_deref()).await?;

    let sql = concat!(
        "INSERT INTO opportunities (id, tenant_id, pipeline_id, stage_id, contact_id, company_id, \
            name, notes, value, currency, probability, expected_close_date, source, metadata, \
            exchange_rate, rate_date, reporting_currency) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9::float8,$10,$11,$12,$13,$14,$15::float8,$16,$17) RETURNING ",
        opp_cols!()
    );
    // ── WHO THIS DEAL IS ABOUT ────────────────────────────────────────────────────────────────
    // Fluid CRM creates the contact from the deal. Doing it safely means the create has to be
    // IDEMPOTENT, and the only field on `contacts` with a uniqueness guard is email
    // (`idx_contacts_tenant_email`, unique on (tenant_id, email) where email is not null). So an
    // auto-created contact requires an EMAIL: find-or-create on anything else would mint a fresh
    // duplicate contact for every deal that names the same person, which is worse than leaving the
    // deal unlinked. A deal with no email and no contact_id stays unlinked, deliberately.
    let contact_id = match (req.contact_id, req.contact_email.as_deref()) {
        (Some(id), _) => {
            // An explicit id must belong to THIS tenant, for the same reason the pipeline above must:
            // otherwise one tenant could attach another tenant's contact to their deal.
            let ok = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM contacts WHERE id = $1 AND tenant_id = $2)",
            )
            .bind(id)
            .bind(tenant_id)
            .fetch_one(&state.db)
            .await?;
            if !ok {
                return Err(AppError::NotFound(format!("Contact {} not found", id)));
            }
            Some(id)
        }
        (None, Some(email)) => {
            let email = email.trim();
            if email.is_empty() {
                None
            } else {
                let existing = sqlx::query_scalar::<_, Uuid>(
                    "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
                )
                .bind(tenant_id)
                .bind(email)
                .fetch_optional(&state.db)
                .await?;

                Some(match existing {
                    Some(id) => id,
                    None => {
                        // first_name/last_name are NOT NULL: split what the deal gave us, and never
                        // store an empty first name (the contact would be unnameable in the console).
                        let (first, last) = match req.contact_name.as_deref().map(str::trim) {
                            Some(n) if !n.is_empty() => match n.split_once(' ') {
                                Some((f, l)) => (f.to_string(), l.to_string()),
                                None => (n.to_string(), String::new()),
                            },
                            _ => (email.to_string(), String::new()),
                        };
                        let id = Uuid::new_v4();
                        // THE DEAL'S COMPANY IS THE NEW PERSON'S EMPLOYER (measured live
                        // 2026-12-08): this door stored a contact with no employer at all, so a
                        // person first known through a deal vanished from that company's own page
                        // (the pane lists `contacts.company_id`). Store the same pair the other
                        // write doors store — the tenant-scoped link plus the name the product
                        // renders (decision t_fbb30c16) — so the company's People list is complete.
                        let deal_company_name = match company_id {
                            Some(cid) => {
                                crate::contacts::company_name_of_tenant(&state.db, cid, tenant_id)
                                    .await?
                            }
                            None => None,
                        };
                        // ON CONFLICT DO NOTHING against the partial unique index: if a concurrent
                        // request created the same contact, this is a no-op and the re-SELECT wins.
                        sqlx::query(
                            r#"INSERT INTO contacts (id, tenant_id, first_name, last_name, email, phone, company, company_id, source,
                                                     created_at, updated_at)
                               VALUES ($1,$2,$3,$4,$5,$6,$7,$8,NULL,NOW(),NOW())
                               ON CONFLICT (tenant_id, email) WHERE email IS NOT NULL DO NOTHING"#,
                        )
                        .bind(id)
                        .bind(tenant_id)
                        .bind(&first)
                        .bind(&last)
                        .bind(email)
                        .bind(&req.contact_phone)
                        .bind(&deal_company_name)
                        .bind(company_id)
                        .execute(&state.db)
                        .await?;

                        let contact_id = sqlx::query_scalar::<_, Uuid>(
                            "SELECT id FROM contacts WHERE tenant_id = $1 AND lower(email) = lower($2) LIMIT 1",
                        )
                        .bind(tenant_id)
                        .bind(email)
                        .fetch_one(&state.db)
                        .await?;
                        // One source vocabulary (kanban t_7da77ddf): this contact came from the
                        // deal's own capture, and with no channel named it is `Manual`.
                        crate::contacts::source::record(&state.db, tenant_id, contact_id, "Manual")
                            .await?;
                        contact_id
                    }
                })
            }
        }
        (None, None) => None,
    };

    let opp = sqlx::query_as::<_, OpportunityFull>(sql)
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(pipeline_id)
        .bind(start_stage_id)
        .bind(contact_id)
        .bind(company_id)
        .bind(&req.name)
        .bind(&req.notes)
        .bind(req.value)
        .bind(&money.currency)
        .bind(req.probability)
        .bind(req.expected_close_date)
        .bind(&req.source)
        .bind(&req.metadata)
        .bind(money.rate)
        .bind(money.rate_date)
        .bind(&money.reporting_currency)
        .fetch_one(&state.db)
        .await?;

    // Log initial stage entry
    sqlx::query(
        "INSERT INTO opportunity_stage_history (id, opportunity_id, to_stage_id) VALUES ($1, $2, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(opp.id)
    .bind(start_stage_id)
    .execute(&state.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!(opp))))
}

pub async fn get(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((pipeline_id, id)): Path<(Uuid, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let sql = concat!(
        "SELECT ",
        opp_cols!(),
        " FROM opportunities WHERE id = $1 AND pipeline_id = $2 AND tenant_id = $3"
    );
    let opp = sqlx::query_as::<_, OpportunityFull>(sql)
        .bind(id)
        .bind(pipeline_id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound(format!("Opportunity {} not found", id)))?;
    Ok(Json(json!(opp)))
}

pub async fn update(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((pipeline_id, id)): Path<(Uuid, Uuid)>,
    Json(req): Json<UpdateOpportunityRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    // Only an explicit currency change re-quotes; an edit that leaves money alone must not move a
    // stored rate (David's condition: a past deal's reported value does not shift).
    let money = match req.currency.as_deref() {
        Some(c) if !c.trim().is_empty() => {
            Some(crate::deals::fx::quote(&state.db, tenant_id, Some(c)).await?)
        }
        _ => None,
    };
    let sql = concat!(
        r#"UPDATE opportunities SET name = COALESCE($1,name), notes = COALESCE($2,notes),
            value = COALESCE($3::float8,value), currency = COALESCE($4,currency),
            contact_id = COALESCE($5,contact_id), company_id = COALESCE($6,company_id),
            probability = COALESCE($7,probability), expected_close_date = COALESCE($8,expected_close_date),
            metadata = COALESCE($9,metadata), is_won = COALESCE($10,is_won),
            is_lost = COALESCE($11,is_lost), lost_reason = COALESCE($12,lost_reason),
            exchange_rate = COALESCE($16::float8, exchange_rate),
            rate_date = COALESCE($17, rate_date),
            reporting_currency = COALESCE($18, reporting_currency),
            updated_at = NOW()
           WHERE id = $13 AND pipeline_id = $14 AND tenant_id = $15 RETURNING "#,
        opp_cols!()
    );
    let opp = sqlx::query_as::<_, OpportunityFull>(sql)
        .bind(&req.name)
        .bind(&req.notes)
        .bind(req.value)
        .bind(money.as_ref().map(|m| m.currency.as_str()))
        .bind(req.contact_id)
        .bind(req.company_id)
        .bind(req.probability)
        .bind(req.expected_close_date)
        .bind(&req.metadata)
        .bind(req.is_won)
        .bind(req.is_lost)
        .bind(&req.lost_reason)
        .bind(id)
        .bind(pipeline_id)
        .bind(tenant_id)
        .bind(money.as_ref().map(|m| m.rate))
        .bind(money.as_ref().map(|m| m.rate_date))
        .bind(money.as_ref().map(|m| m.reporting_currency.as_str()))
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound(format!("Opportunity {} not found", id)))?;

    // Log audit event
    // A deal can also be closed WON from this edit door (is_won flipped by a plain update). Save
    // which touch gets credit for the sale here too, so no won-deal door leaves the credit unset
    // (kanban t_5595cd40). Idempotent: a second call for the same deal writes nothing.
    if opp.is_won {
        crate::analytics::sales::attribute_deal(&state.db, tenant_id, id).await;
    }
    audit::logger::log_event(
        &state.db,
        tenant_id,
        Some(Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?),
        "opportunity.updated",
        "opportunity",
        Some(id),
        Some(json!({"updated": true})),
        None,
    )
    .await;

    Ok(Json(json!(opp)))
}

pub async fn delete(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((pipeline_id, id)): Path<(Uuid, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
    // The deal's name and value, read before the row goes (see contacts::delete).
    let gone: Option<(String, Option<f64>)> = sqlx::query_as(
        "SELECT name, value::float8 FROM opportunities \
          WHERE id = $1 AND pipeline_id = $2 AND tenant_id = $3",
    )
    .bind(id)
    .bind(pipeline_id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?;
    let r = sqlx::query(
        "DELETE FROM opportunities WHERE id = $1 AND pipeline_id = $2 AND tenant_id = $3",
    )
    .bind(id)
    .bind(pipeline_id)
    .bind(tenant_id)
    .execute(&state.db)
    .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Opportunity {} not found", id)));
    }
    if let Some((name, value)) = gone {
        audit::logger::log_event(
            &state.db,
            tenant_id,
            Some(user_id),
            "opportunity.deleted",
            "opportunity",
            Some(id),
            Some(json!({"name": name, "value": value})),
            None,
        )
        .await;
    }
    Ok(Json(json!({"message": "Opportunity deleted successfully"})))
}
