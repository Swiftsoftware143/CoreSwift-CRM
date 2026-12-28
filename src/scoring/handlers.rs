use super::engine;
use super::models::*;
use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

pub async fn list_rules(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(
        json!({"rules": sqlx::query_as::<_,ScoreRule>("SELECT * FROM score_rules WHERE tenant_id=$1 ORDER BY name").bind(t).fetch_all(&s.db).await?}),
    ))
}

pub async fn create_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateRuleRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if r.name.is_empty() || r.event_type.is_empty() {
        return Err(AppError::Validation("Name and event_type required".into()));
    }
    // Free-text hygiene before the write (`security::free_text`): a NUL in either field reached the
    // INSERT and answered a raw 500 that saved nothing.
    let name = crate::security::free_text::single_line(&r.name, "Rule name", 200)?;
    let event_type = crate::security::free_text::single_line(&r.event_type, "Event type", 80)?;
    let dir = r.direction.unwrap_or_else(|| "add".into());
    if dir != "add" && dir != "subtract" {
        return Err(AppError::Validation(
            "Direction must be add/subtract".into(),
        ));
    }
    // Rule ceiling (`limit_scoring_rules`, migration 114): the plan table sells "Pro 3 / Enterprise
    // unlimited". It counts the OPERATOR'S OWN criteria — the seeded product defaults (is_default)
    // ship on every account (lead-scoring spec, migration 334) and must never fill the quota.
    // ADD path only.
    let existing: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM score_rules WHERE tenant_id = $1 AND is_default = false",
    )
    .bind(t)
    .fetch_one(&s.db)
    .await?;
    crate::features::enforce_usage_limit(
        &s.db,
        t,
        crate::features::SCORING_RULES_LIMIT_KEY,
        "Scoring rules",
        "rules",
        existing,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!(sqlx::query_as::<_,ScoreRule>("INSERT INTO score_rules(id,tenant_id,name,event_type,points,direction) VALUES($1,$2,$3,$4,$5,$6) RETURNING *")
        .bind(Uuid::new_v4()).bind(t).bind(&name).bind(&event_type).bind(r.points).bind(&dir).fetch_one(&s.db).await?))))
}

pub async fn update_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateRuleRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // Same free-text hygiene as the create door.
    let name = crate::security::free_text::optional_line(r.name.as_deref(), "Rule name", 200)?;
    let event_type =
        crate::security::free_text::optional_line(r.event_type.as_deref(), "Event type", 80)?;
    Ok(Json(json!(sqlx::query_as::<_,ScoreRule>("UPDATE score_rules SET name=COALESCE($1,name), event_type=COALESCE($2,event_type), points=COALESCE($3,points), direction=COALESCE($4,direction), is_active=COALESCE($5,is_active), updated_at=NOW() WHERE id=$6 AND tenant_id=$7 RETURNING *")
        .bind(&name).bind(&event_type).bind(r.points).bind(&r.direction).bind(r.is_active).bind(id).bind(t).fetch_optional(&s.db).await?.ok_or(AppError::NotFound(format!("Score rule {id} not found")))?)))
}

pub async fn delete_rule(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let r = sqlx::query("DELETE FROM score_rules WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!("Score rule {id} not found")));
    }
    Ok(Json(json!({"message":"Deleted"})))
}

pub async fn get_score(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(cid): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    // Recompute first (fit + faded engagement + the ready-now window), so the score a card shows
    // is never a stale stored total.
    let score = engine::refresh_score(&s.db, t, cid).await?;

    // WHY: every history row already carries its reason ("Survey click, +5").
    let reasons: Vec<serde_json::Value> =
        sqlx::query_as::<_, (String, i32, Option<String>, chrono::DateTime<chrono::Utc>)>(
            "SELECT event_type, points, reason, created_at FROM score_history \
          WHERE tenant_id=$1 AND contact_id=$2 ORDER BY created_at DESC LIMIT 50",
        )
        .bind(t)
        .bind(cid)
        .fetch_all(&s.db)
        .await?
        .into_iter()
        .map(|(event_type, points, reason, created_at)| {
            serde_json::json!({
                "event_type": event_type,
                "points": points,
                "reason": reason.unwrap_or_else(|| format!("{event_type}, {:+}", points)),
                "created_at": created_at,
            })
        })
        .collect();

    let fit: Option<(i32, String, serde_json::Value)> = sqlx::query_as(
        "SELECT points, reason, signals FROM fit_scores WHERE tenant_id=$1 AND contact_id=$2 LIMIT 1",
    )
    .bind(t)
    .bind(cid)
    .fetch_optional(&s.db)
    .await?;

    let mut out = serde_json::to_value(&score).unwrap_or(serde_json::Value::Null);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("score".into(), json!(score.total_score));
        obj.insert("band".into(), json!(score.category));
        obj.insert(
            "ready_now".into(),
            json!(score
                .ready_until
                .map(|r| r > chrono::Utc::now())
                .unwrap_or(false)),
        );
        obj.insert("reasons".into(), json!(reasons));
        obj.insert(
            "fit".into(),
            json!({
                "points": fit.as_ref().map(|f| f.0).unwrap_or(0),
                "reason": fit.as_ref().map(|f| f.1.clone()).unwrap_or_default(),
                "signals": fit.as_ref().map(|f| f.2.clone()).unwrap_or(serde_json::json!({})),
            }),
        );
    }
    Ok(Json(out))
}

pub async fn calculate_score(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(cid): Path<Uuid>,
    Json(r): Json<ScoreEventRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if r.event_type.is_empty() {
        return Err(AppError::Validation("event_type required".into()));
    }
    Ok(Json(json!(
        engine::calculate_score(&s.db, t, cid, &r.event_type).await?
    )))
}

pub async fn get_score_history(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(cid): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(
        json!({"history": sqlx::query_as::<_,ScoreHistory>("SELECT * FROM score_history WHERE tenant_id=$1 AND contact_id=$2 ORDER BY created_at DESC").bind(t).bind(cid).fetch_all(&s.db).await?}),
    ))
}

pub async fn score_distribution(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let dist = sqlx::query_as::<_,(String,i64)>("SELECT category, COUNT(*) FROM scores WHERE tenant_id=$1 GROUP BY category ORDER BY category").bind(t).fetch_all(&s.db).await?;
    let total: i64 = dist.iter().map(|(_, c)| c).sum();
    Ok(Json(json!({"distribution":dist,"total":total})))
}

pub async fn list_thresholds(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(
        json!({"thresholds": sqlx::query_as::<_,ScoringThreshold>("SELECT * FROM scoring_thresholds WHERE tenant_id=$1 ORDER BY min_score").bind(t).fetch_all(&s.db).await?}),
    ))
}

pub async fn create_threshold(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateThresholdRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if r.min_score < 0 {
        return Err(AppError::Validation("min_score must be >= 0".into()));
    }
    Ok((StatusCode::CREATED, Json(json!(sqlx::query_as::<_,ScoringThreshold>(
        "INSERT INTO scoring_thresholds(id,tenant_id,pipeline_id,min_score,max_score,target_stage_id,action,action_config) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING *"
    )
    .bind(Uuid::new_v4())
    .bind(t)
    .bind(r.pipeline_id)
    .bind(r.min_score)
    .bind(r.max_score)
    .bind(r.target_stage_id)
    .bind(r.action.unwrap_or_else(|| "move_stage".into()))
    .bind(r.action_config.unwrap_or_else(|| serde_json::json!({})))
    .fetch_one(&s.db)
    .await?))))
}

pub async fn delete_threshold(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let r = sqlx::query("DELETE FROM scoring_thresholds WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Scoring threshold {id} not found"
        )));
    }
    Ok(Json(json!({"message":"Deleted"})))
}

pub async fn list_webhooks(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(
        json!({"webhooks": sqlx::query_as::<_,ScoringWebhook>("SELECT * FROM scoring_webhooks WHERE tenant_id=$1 ORDER BY name").bind(t).fetch_all(&s.db).await?}),
    ))
}

pub async fn create_webhook(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CreateWebhookRequest>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if r.name.is_empty() || r.url.is_empty() {
        return Err(AppError::Validation("Name and url required".into()));
    }
    if r.min_score < 0 {
        return Err(AppError::Validation("min_score must be >= 0".into()));
    }
    Ok((StatusCode::CREATED, Json(json!(sqlx::query_as::<_,ScoringWebhook>(
        "INSERT INTO scoring_webhooks(id,tenant_id,name,url,min_score,max_score,event_type,headers) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING *"
    )
    .bind(Uuid::new_v4())
    .bind(t)
    .bind(&r.name)
    .bind(&r.url)
    .bind(r.min_score)
    .bind(r.max_score)
    .bind(&r.event_type)
    .bind(r.headers.unwrap_or_else(|| serde_json::json!({})))
    .fetch_one(&s.db)
    .await?))))
}

pub async fn delete_webhook(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let r = sqlx::query("DELETE FROM scoring_webhooks WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(t)
        .execute(&s.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Scoring webhook {id} not found"
        )));
    }
    Ok(Json(json!({"message":"Deleted"})))
}

// ── The hot-lead bar (kanban t_97689541) ────────────────────────────────────────────────────────
//
// The scoring engine ranks contacts; the TOP of that range used to do nothing at all, so a "hot"
// lead was a number somebody had to notice. The bar lives here because this is the screen an
// operator is on when they ask "what happens when a lead goes hot", and the tasks the bar produces
// live in the tasks module (`src/tasks/`). Everything is per workspace (`tenants.settings ->
// 'lead_tasks'`), so one account's bar can never apply to another's leads.

/// GET /api/scoring/lead-tasks — the workspace's bar, and what it has produced so far.
pub async fn get_lead_task_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let settings = crate::tasks::settings::read(&s.db, t).await?;
    let generated_total: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM tasks WHERE tenant_id = $1 AND source = 'score_threshold'",
    )
    .bind(t)
    .fetch_one(&s.db)
    .await?;
    let generated_open: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM tasks \
          WHERE tenant_id = $1 AND source = 'score_threshold' AND status = 'open'",
    )
    .bind(t)
    .fetch_one(&s.db)
    .await?;
    Ok(Json(json!({
        "settings": settings,
        "generated_total": generated_total,
        "generated_open": generated_open,
        "bands": {
            "interested_max": INTERESTED_MAX,
            "qualified_max": QUALIFIED_MAX,
            "hot_max": HOT_MAX,
        },
    })))
}

/// PUT /api/scoring/lead-tasks — change the bar. A field left out keeps its stored value; a value
/// outside the bar's range is refused with the field named (`threshold must be between 1 and 100`).
pub async fn update_lead_task_settings(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<crate::tasks::models::UpdateHotLeadSettings>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let current = crate::tasks::settings::read(&s.db, t).await?;
    let next = crate::tasks::settings::merge(&current, &req)?;
    let saved = crate::tasks::settings::write(&s.db, t, &next).await?;
    Ok(Json(json!({ "settings": saved })))
}
