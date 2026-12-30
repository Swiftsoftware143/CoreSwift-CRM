use axum::{
    extract::{Extension, Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

use super::models::*;
use super::opportunity::{opp_cols, OpportunityFull};
use crate::audit;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

pub async fn list_pipelines(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let mut pipelines = sqlx::query_as::<_, Pipeline>(
        "SELECT * FROM pipelines WHERE tenant_id = $1 AND is_active = true ORDER BY name",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await?;

    // ── THE BOARD MUST NEVER OPEN EMPTY (2026-12-07) ────────────────────────────────────────────
    // Measured live: a 2026-10-13 signup (marcusjreed-…) still held ZERO pipelines, because the
    // 019 seed migration runs once per install and the signup door only began seeding a workspace
    // on 2026-12-04. The write paths self-heal (`deals::writer::ensure_pipeline`, also used by the
    // external push), but a customer who only READS the Deals board was left with an empty screen
    // and a "+ New Pipeline" button — a workspace that cannot show a single column until somebody
    // invents a sales process. Reading is where a workspace is first seen, so the heal belongs
    // here too, and it is the same function the signup door calls (one writer, no second recipe).
    //
    // Portfolio workspaces (SwiftImpact, ZaarHub, Giraudy — David's own demos) are deliberately
    // EXCLUDED: they are never modified automatically. They can still be seeded by a deal write.
    if pipelines.is_empty() {
        let is_portfolio: bool =
            sqlx::query_scalar("SELECT COALESCE(is_portfolio, false) FROM tenants WHERE id = $1")
                .bind(tenant_id)
                .fetch_optional(&state.db)
                .await?
                .unwrap_or(false);
        if !is_portfolio {
            match crate::deals::writer::ensure_pipeline(&state, tenant_id, None, None).await {
                Ok((pid, created)) => {
                    tracing::info!(
                        "pipelines: workspace {} had no pipeline — default seeded (created={created}, id={pid})",
                        tenant_id
                    );
                    pipelines = sqlx::query_as::<_, Pipeline>(
                        "SELECT * FROM pipelines WHERE tenant_id = $1 AND is_active = true ORDER BY name",
                    )
                    .bind(tenant_id)
                    .fetch_all(&state.db)
                    .await?;
                }
                Err(e) => {
                    // A failed heal must not turn a readable board into a 500: report the empty
                    // list and leave the alarm in the log.
                    tracing::warn!("pipelines: default seed refused for {}: {:?}", tenant_id, e);
                }
            }
        }
    }

    let mut result = Vec::new();
    for pipeline in pipelines {
        let stages = sqlx::query_as::<_, PipelineStage>(
            "SELECT * FROM pipeline_stages WHERE pipeline_id = $1 ORDER BY position",
        )
        .bind(pipeline.id)
        .fetch_all(&state.db)
        .await?;
        result.push(PipelineWithStages { pipeline, stages });
    }
    Ok(Json(json!({ "pipelines": result })))
}

pub async fn create_pipeline(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(mut req): Json<CreatePipelineRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    // FREE-TEXT HYGIENE BEFORE THE WRITE (`security::free_text`). Measured live 2026-11-26:
    // `POST /api/pipelines {"name":"P\u0000ipe"}` answered 500 "Database error" because the NUL
    // reached the INSERT; the description had the same hole.
    req.name = crate::security::free_text::single_line(&req.name, "Pipeline name", 255)?;
    req.description = crate::security::free_text::nul_free(req.description);

    // Usage ceiling (`limit_pipelines`): checked on the route that ADDS a pipeline and nowhere else
    // — its GET/PATCH/DELETE siblings must keep working at the ceiling, or the tenant cannot even
    // free a slot (kanban t_f49e4299).
    let pipeline_usage = crate::features::count_pipelines(&state.db, tenant_id).await;
    crate::features::enforce_usage_limit(
        &state.db,
        tenant_id,
        "limit_pipelines",
        "Pipeline",
        "pipelines",
        pipeline_usage,
    )
    .await?;

    let pipeline = sqlx::query_as::<_, Pipeline>(
        r#"INSERT INTO pipelines (id, tenant_id, name, description, is_default) VALUES ($1,$2,$3,$4,$5) RETURNING *"#
    ).bind(Uuid::new_v4()).bind(tenant_id).bind(&req.name).bind(&req.description)
    .bind(req.is_default.unwrap_or(false)).fetch_one(&state.db).await
    .map_err(|e| match e {
        // `idx_pipelines_tenant_name_unique` (migration 110). The guard is what stops a re-seed creating a
        // duplicate "Sales Pipeline" (measured live: one tenant had two, 3 days apart), but a unique
        // violation on its own surfaces as a raw 500 for a name the operator can plainly see is taken.
        // The constraint is right; the answer has to say WHY — the same rule the other write paths follow.
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            AppError::Validation(format!(
                "A pipeline named '{}' already exists on this account",
                req.name.trim()
            ))
        }
        other => other.into(),
    })?;
    // A pipeline created HERE must be usable immediately. The API-push path and the first-deal
    // path both seed the canonical starter stages (`deals::writer::ensure_default_stages`), so a
    // pipeline created from the console was the one shape that came back empty: the board painted
    // no columns and the only way to get one was to invent stages by hand (measured 2026-12-04:
    // `POST /api/pipelines` -> `GET /api/pipelines/:id/stages` = []). It inserts only when the
    // pipeline has NONE, so an existing shape is never touched.
    crate::deals::writer::ensure_default_stages(&state, tenant_id, pipeline.id).await?;
    Ok((StatusCode::CREATED, Json(json!(pipeline))))
}

pub async fn get_pipeline(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let pipeline =
        sqlx::query_as::<_, Pipeline>("SELECT * FROM pipelines WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or(AppError::NotFound(format!("Pipeline {} not found", id)))?;
    let stages = sqlx::query_as::<_, PipelineStage>(
        "SELECT * FROM pipeline_stages WHERE pipeline_id = $1 ORDER BY position",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(PipelineWithStages { pipeline, stages })))
}

pub async fn update_pipeline(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(mut req): Json<UpdatePipelineRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    // Same hygiene as the create door (see `security::free_text`).
    if let Some(raw) = req.name.as_deref() {
        req.name = Some(crate::security::free_text::single_line(
            raw,
            "Pipeline name",
            255,
        )?);
    }
    req.description = crate::security::free_text::nul_free(req.description);
    let pipeline = sqlx::query_as::<_, Pipeline>(
        r#"UPDATE pipelines SET name = COALESCE($1,name), description = COALESCE($2,description),
            is_default = COALESCE($3,is_default), is_active = COALESCE($4,is_active), updated_at = NOW()
           WHERE id = $5 AND tenant_id = $6 RETURNING *"#
    ).bind(&req.name).bind(&req.description).bind(req.is_default).bind(req.is_active)
    .bind(id).bind(tenant_id).fetch_optional(&state.db).await?
    .ok_or(AppError::NotFound(format!("Pipeline {} not found", id)))?;

    // Log audit event
    audit::logger::log_event(
        &state.db,
        tenant_id,
        Some(Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?),
        "pipeline.updated",
        "pipeline",
        Some(id),
        Some(json!({"updated": true})),
        None,
    )
    .await;

    Ok(Json(json!(pipeline)))
}

pub async fn delete_pipeline(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
    // The name, read before the row goes (see contacts::delete).
    let gone: Option<String> =
        sqlx::query_scalar("SELECT name FROM pipelines WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await?;
    let Some(name) = gone else {
        return Err(AppError::NotFound(format!("Pipeline {} not found", id)));
    };
    // ── THE LAST PIPELINE IS NOT DELETABLE (2026-12-07) ────────────────────────────────────────
    // Deals live in a pipeline's stages, so deleting the only one strands every deal behind a
    // screen with no columns. Measured live: two workspaces (one a real 2026-10-13 customer) held
    // zero pipelines and zero stages, and the delete door has never refused anything. The read
    // path now seeds a default for a workspace that has none, and this guard keeps the two doors
    // from fighting: you can start over only by creating the replacement FIRST.
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pipelines WHERE tenant_id = $1 AND is_active = true",
    )
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;
    if remaining <= 1 {
        return Err(AppError::Validation(
            "This is your only pipeline, and your deals sit in its stages. Create another pipeline first, then delete this one."
                .into(),
        ));
    }
    // ── A PIPELINE THAT HOLDS DEALS IS NOT DELETABLE (2026-12-07) ──────────────────────────────
    // `opportunities.pipeline_id` is ON DELETE CASCADE and `opportunities.stage_id` is RESTRICT, so
    // deleting a pipeline used to remove every deal it held with no warning and no recovery. The
    // console's Remove button now says so, but a refusal here is the only thing that holds for every
    // caller of the route (the tenant board's own delete, the API, a future client). The count is
    // tenant-scoped so a cross-tenant id can never name somebody else's rows.
    let held: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM opportunities WHERE pipeline_id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;
    if held > 0 {
        return Err(AppError::Validation(format!(
            "This pipeline still holds {} deal{}. Move or delete {} before removing the pipeline, so nothing is lost.",
            held,
            if held == 1 { "" } else { "s" },
            if held == 1 { "it" } else { "them" }
        )));
    }
    let r = sqlx::query("DELETE FROM pipelines WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_id)
        .execute(&state.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Pipeline {} not found", id)));
    }
    {
        audit::logger::log_event(
            &state.db,
            tenant_id,
            Some(user_id),
            "pipeline.deleted",
            "pipeline",
            Some(id),
            Some(json!({"name": name})),
            None,
        )
        .await;
    }
    Ok(Json(json!({"message": "Pipeline deleted successfully"})))
}

pub async fn list_stages(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(pipeline_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    sqlx::query("SELECT 1 FROM pipelines WHERE id = $1 AND tenant_id = $2")
        .bind(pipeline_id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound(format!(
            "Pipeline {} not found",
            pipeline_id
        )))?;
    let stages = sqlx::query_as::<_, PipelineStage>(
        "SELECT * FROM pipeline_stages WHERE pipeline_id = $1 ORDER BY position",
    )
    .bind(pipeline_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "stages": stages })))
}

pub async fn create_stage(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(pipeline_id): Path<Uuid>,
    Json(req): Json<CreateStageRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    sqlx::query("SELECT 1 FROM pipelines WHERE id = $1 AND tenant_id = $2")
        .bind(pipeline_id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound(format!(
            "Pipeline {} not found",
            pipeline_id
        )))?;
    let stage = sqlx::query_as::<_, PipelineStage>(
        r#"INSERT INTO pipeline_stages (id, pipeline_id, name, color, position, probability)
           VALUES ($1,$2,$3,$4,$5,$6) RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(pipeline_id)
    .bind(&req.name)
    .bind(&req.color)
    .bind(req.position.unwrap_or(0))
    .bind(req.probability)
    .fetch_one(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(json!(stage))))
}

pub async fn update_stage(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((pipeline_id, stage_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<UpdateStageRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    sqlx::query("SELECT 1 FROM pipelines WHERE id = $1 AND tenant_id = $2")
        .bind(pipeline_id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound(format!(
            "Pipeline {} not found",
            pipeline_id
        )))?;
    let stage = sqlx::query_as::<_, PipelineStage>(
        r#"UPDATE pipeline_stages SET name = COALESCE($1,name),
            color = COALESCE($2,color), position = COALESCE($3,position),
            is_won = COALESCE($4,is_won), is_lost = COALESCE($5,is_lost),
            probability = COALESCE($6,probability), updated_at = NOW()
           WHERE id = $7 AND pipeline_id = $8 RETURNING *"#,
    )
    .bind(&req.name)
    .bind(&req.color)
    .bind(req.position)
    .bind(req.is_won)
    .bind(req.is_lost)
    .bind(req.probability)
    .bind(stage_id)
    .bind(pipeline_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound(format!("Stage {} not found", stage_id)))?;
    Ok(Json(json!(stage)))
}

pub async fn delete_stage(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((_pipeline_id, stage_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let r = sqlx::query(
        "DELETE FROM pipeline_stages WHERE id = $1 AND pipeline_id IN (SELECT id FROM pipelines WHERE tenant_id = $2)"
    ).bind(stage_id).bind(tenant_id).execute(&state.db).await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Stage {} not found", stage_id)));
    }
    Ok(Json(json!({"message": "Stage deleted successfully"})))
}

pub async fn move_opportunity(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((pipeline_id, stage_id, opportunity_id)): Path<(Uuid, Uuid, Uuid)>,
    Json(_req): Json<MoveOpportunityRequest>,
) -> ApiResult<impl IntoResponse> {
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let stage = sqlx::query_as::<_, PipelineStage>(
        "SELECT * FROM pipeline_stages WHERE id = $1 AND pipeline_id = $2",
    )
    .bind(stage_id)
    .bind(pipeline_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound(format!("Stage {} not found", stage_id)))?;

    // `value` is NUMERIC in Postgres: decode it as float8 (see OPP_COLS) or sqlx rejects the row.
    let opp_sql = concat!(
        "SELECT ",
        opp_cols!(),
        " FROM opportunities WHERE id = $1 AND tenant_id = $2"
    );
    let opp = sqlx::query_as::<_, OpportunityFull>(opp_sql)
        .bind(opportunity_id)
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound(format!(
            "Opportunity {} not found",
            opportunity_id
        )))?;

    let prev_stage = opp.stage_id;
    let status = if stage.is_won {
        "won"
    } else if stage.is_lost {
        "lost"
    } else {
        "open"
    };

    // ── A WON DEAL MUST NAME A PERSON (kanban t_939b2e68) ────────────────────────────────────────
    // A won deal feeds the purchases ledger, and a purchase row requires a contact — so closing a
    // deal that names nobody recorded the win and then dropped the sale out of every lifetime figure
    // without a word. The pipeline board is the door the console actually uses, so the refusal has to
    // be here. An opportunity has no email and no phone column, so there is nothing to resolve: this
    // door can only refuse, in words, and name the remedy.
    if stage.is_won && opp.contact_id.is_none() {
        return Err(AppError::Validation(crate::sales_linkage::deal_refusal(
            &opp.name,
        )));
    }

    // opportunities has no `status` column: a won/lost stage flips the boolean flags.
    sqlx::query(
        "UPDATE opportunities SET stage_id = $1, is_won = $2, is_lost = $3, probability = $4, updated_at = NOW() WHERE id = $5"
    ).bind(stage_id).bind(stage.is_won).bind(stage.is_lost).bind(stage.probability).bind(opportunity_id).execute(&state.db).await?;
    // THE CANVAS HEARS THE STAGE MOVE (Card 22, INSTALL.md step 5): from the stage it was in to the
    // one it now sits in. A deal with no contact fires nothing — the canvas starts per contact.
    if let Some(cid) = opp.contact_id {
        crate::canvas_host::fire_deal_stage(
            tenant_id,
            cid,
            opportunity_id,
            pipeline_id,
            Some(prev_stage),
            stage_id,
        )
        .await;
    }
    // Feed the ledger (kanban C8) when the move closed the deal as WON. Idempotent, and a deal with no
    // contact or no value records nothing rather than inventing an owner.
    if stage.is_won {
        // Logged, not discarded: a swallowed error here looked like a working feature (kanban
        // t_939b2e68 — measured: a $2,200 deal closed won recorded no purchase at all).
        crate::products::record_deal_purchase_logged(&state.db, tenant_id, opportunity_id).await;
        // ── A WON DEAL ASKS FOR A REVIEW (kanban t_a43781bc) ──────────────────────────────────
        // This is the door the console's board actually takes; the deals writer's stage hook covers
        // the other doors. Both call ONE enrolment writer, so a deal won twice asks once.
        crate::campaigns::enrol::fire_deal_won(&state.db, tenant_id, opportunity_id).await;
    }

    sqlx::query(
        "INSERT INTO opportunity_stage_history (id, opportunity_id, from_stage_id, to_stage_id, moved_by) VALUES ($1,$2,$3,$4,$5)"
    ).bind(Uuid::new_v4()).bind(opportunity_id).bind(prev_stage).bind(stage_id).bind(user_id).execute(&state.db).await?;

    // ── THE STAGE AUTOMATIONS MUST RUN ON THE DOOR PEOPLE USE (measured 2026-11-21) ────────────────
    // `fire_stage_trigger` was only called by the deals writer, so a deal moved on the pipeline board -
    // the path the console actually takes - flipped the stage and told no rule. "Won deal -> Customer
    // tag" therefore never fired for anyone using the board: measured live, a deal moved to Won with a
    // contact attached left the contact with no tag at all. Same class as every other two-door bug.
    crate::automation::engine::fire_stage_trigger(
        &state.db,
        tenant_id,
        opportunity_id,
        stage_id,
        Some(user_id),
    )
    .await;

    Ok(Json(
        json!({"message": "Opportunity moved", "from_stage_id": prev_stage, "to_stage_id": stage_id, "status": status}),
    ))
}

pub async fn pipeline_analytics(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(pipeline_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let pipeline =
        sqlx::query_as::<_, Pipeline>("SELECT * FROM pipelines WHERE id = $1 AND tenant_id = $2")
            .bind(pipeline_id)
            .bind(tenant_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or(AppError::NotFound(format!(
                "Pipeline {} not found",
                pipeline_id
            )))?;

    let stages = sqlx::query_as::<_, PipelineStage>(
        "SELECT * FROM pipeline_stages WHERE pipeline_id = $1 ORDER BY position",
    )
    .bind(pipeline_id)
    .fetch_all(&state.db)
    .await?;

    let total_opps: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM opportunities WHERE pipeline_id = $1 AND tenant_id = $2",
    )
    .bind(pipeline_id)
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;

    let won_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM opportunities WHERE pipeline_id = $1 AND tenant_id = $2 AND is_won = true",
    )
    .bind(pipeline_id)
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;

    let lost_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM opportunities WHERE pipeline_id = $1 AND tenant_id = $2 AND is_lost = true",
    )
    .bind(pipeline_id)
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;

    // MONEY IS PER CURRENCY. There is deliberately no "total_value" here: this app has no
    // exchange rate for a deal that never stored one, and adding EUR to USD would produce a
    // figure that is not a sum of anything (David, 2026-11-20 — multi-currency is core).
    let by_currency = money_by_currency(&state.db, tenant_id, pipeline_id, None).await?;

    let closed = won_count + lost_count;
    let win_rate = if closed > 0 {
        won_count as f64 / closed as f64
    } else {
        0.0
    };

    let mut stage_analytics = Vec::new();
    for stage in &stages {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM opportunities WHERE stage_id = $1 AND tenant_id = $2",
        )
        .bind(stage.id)
        .bind(tenant_id)
        .fetch_one(&state.db)
        .await?;

        let avg_time: f64 = sqlx::query_scalar(
            r#"SELECT COALESCE(AVG(EXTRACT(EPOCH FROM (sh2.moved_at - sh1.moved_at)) / 86400.0), 0)::float8
               FROM opportunity_stage_history sh1
               JOIN opportunity_stage_history sh2 ON sh2.opportunity_id = sh1.opportunity_id
               WHERE sh1.to_stage_id = $1 AND sh2.from_stage_id = $1 AND sh2.moved_at > sh1.moved_at"#,
        )
        .bind(stage.id)
        .fetch_one(&state.db)
        .await?;

        let conv = if total_opps > 0 {
            (won_count as f64 / total_opps as f64) * 100.0
        } else {
            0.0
        };

        stage_analytics.push(StageAnalytics {
            stage_id: stage.id,
            stage_name: stage.name.clone(),
            count,
            avg_time_in_days: (avg_time * 100.0).round() / 100.0,
            conversion_rate: (conv * 100.0).round() / 100.0,
            by_currency: money_by_currency(&state.db, tenant_id, pipeline_id, Some(stage.id))
                .await?,
            reporting: reporting_money(&state.db, tenant_id, pipeline_id, Some(stage.id)).await?,
        });
    }

    Ok(Json(json!(PipelineAnalytics {
        pipeline_id,
        pipeline_name: pipeline.name,
        total_opportunities: total_opps,
        won_count,
        lost_count,
        win_rate: (win_rate * 1000.0).round() / 1000.0,
        by_currency,
        reporting: reporting_money(&state.db, tenant_id, pipeline_id, None).await?,
        stages: stage_analytics,
    })))
}

/// The same money, converted into the workspace's reporting currency from each deal's STORED
/// rate. This is the number a mixed-currency workspace reads when it wants ONE figure — and it is
/// derived from facts the deal kept, not from today's market, so a past period does not move.
async fn reporting_money(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    pipeline_id: Uuid,
    stage_id: Option<Uuid>,
) -> Result<ReportingMoney, AppError> {
    let reporting = crate::deals::fx::workspace_reporting_currency(db, tenant_id).await?;
    if reporting.is_empty() {
        return Ok(ReportingMoney {
            currency: String::new(),
            total_value: 0.0,
            weighted_value: 0.0,
            unconverted_count: 0,
        });
    }
    let row: (f64, f64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(x.conv),0)::float8,
                COALESCE(SUM(x.conv * COALESCE(x.probability,0) / 100.0),0)::float8,
                COUNT(*) FILTER (WHERE x.conv IS NULL) AS unconverted
           FROM (
             SELECT o.probability,
                    CASE
                      WHEN upper(COALESCE(o.currency,'')) = upper($4) THEN o.value
                      WHEN o.exchange_rate IS NOT NULL
                           AND upper(COALESCE(o.reporting_currency, o.currency)) = upper($4)
                          THEN o.value * o.exchange_rate
                    END AS conv
               FROM opportunities o
              WHERE o.tenant_id = $1 AND o.pipeline_id = $2
                AND ($3::uuid IS NULL OR o.stage_id = $3)
           ) x",
    )
    .bind(tenant_id)
    .bind(pipeline_id)
    .bind(stage_id)
    .bind(&reporting)
    .fetch_one(db)
    .await?;
    Ok(ReportingMoney {
        currency: reporting,
        total_value: row.0,
        weighted_value: row.1,
        unconverted_count: row.2,
    })
}

/// Deal value grouped by currency, for a whole pipeline or one stage of it.
///
/// One statement, one grouping key: currency is the dimension that makes the number meaningful,
/// and `weighted_value` (value x probability) is reported beside it so the board can show what is
/// actually expected rather than what is hoped for.
async fn money_by_currency(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    pipeline_id: Uuid,
    stage_id: Option<Uuid>,
) -> Result<Vec<CurrencyAmount>, AppError> {
    let rows: Vec<CurrencyAmount> = sqlx::query_as(
        "SELECT COALESCE(currency,'') AS currency,
                COUNT(*) AS deal_count,
                COALESCE(SUM(value),0)::float8 AS total_value,
                COALESCE(SUM(value * COALESCE(probability,0) / 100.0),0)::float8 AS weighted_value
           FROM opportunities
          WHERE tenant_id = $1 AND pipeline_id = $2
            AND ($3::uuid IS NULL OR stage_id = $3)
          GROUP BY COALESCE(currency,'')
          ORDER BY 1",
    )
    .bind(tenant_id)
    .bind(pipeline_id)
    .bind(stage_id)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

/// `POST /api/pipelines/:pipeline_id/quoted-stage` (kanban t_6adfc57b, Card 4) — add a "Quoted"
/// stage to an EXISTING pipeline from the console's "Add Quoted stage" button. Idempotent: when
/// the pipeline already has a stage named Quoted (any case) the existing stage is returned with
/// `created: false`; otherwise the new stage sits after the last open stage and the closed stages
/// move down one place. Nothing else on the pipeline changes.
pub async fn add_quoted_stage(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(pipeline_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pipelines WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(pipeline_id)
    .bind(tenant_id)
    .fetch_one(&state.db)
    .await?;
    if !exists {
        return Err(AppError::NotFound(format!(
            "Pipeline {} not found",
            pipeline_id
        )));
    }
    let existing: Option<PipelineStage> = sqlx::query_as(
        "SELECT * FROM pipeline_stages
          WHERE pipeline_id = $1 AND tenant_id = $2 AND lower(name) = 'quoted'
          ORDER BY position LIMIT 1",
    )
    .bind(pipeline_id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?;
    if let Some(stage) = existing {
        return Ok((
            StatusCode::OK,
            Json(json!({ "created": false, "stage": stage })),
        ));
    }
    let mut tx = state.db.begin().await?;
    // Insert after the last OPEN stage; a won/lost stage keeps its place at the end.
    let last_open: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(position) FROM pipeline_stages
          WHERE pipeline_id = $1 AND tenant_id = $2
            AND is_won = false AND is_lost = false",
    )
    .bind(pipeline_id)
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await?;
    let position = last_open.map(|p| p + 1).unwrap_or(0);
    sqlx::query(
        "UPDATE pipeline_stages SET position = position + 1, updated_at = NOW()
          WHERE pipeline_id = $1 AND tenant_id = $2 AND position >= $3",
    )
    .bind(pipeline_id)
    .bind(tenant_id)
    .bind(position)
    .execute(&mut *tx)
    .await?;
    let stage: PipelineStage = sqlx::query_as(
        "INSERT INTO pipeline_stages
            (id, pipeline_id, tenant_id, name, color, position, probability, is_won, is_lost)
         VALUES ($1,$2,$3,'Quoted','#8b5cf6',$4,50,false,false) RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(pipeline_id)
    .bind(tenant_id)
    .bind(position)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "created": true, "stage": stage })),
    ))
}
