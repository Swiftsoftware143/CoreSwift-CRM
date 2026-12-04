//! Handlers for the cadence screen — see `mod.rs` for why this door exists.

use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, State},
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

/// The four steps the seed writes, in the order a lead meets them. Kept here as well as in
/// `automation::defaults` so the screen can say "this step is missing — restore it" for a step a
/// customer deleted, which the row query alone cannot know.
const EXPECTED_STEPS: [&str; 4] = ["new_lead", "no_reply_3d", "email_opened", "quiet_30d"];

/// The AI-consuming capabilities that exist in this app, named for the screen.
///
/// ONE source of truth for the copy, and it is kept honest by the feature keys the call sites
/// actually pass to `ai::router::route_to_llm_tracked` (measured 2026-12-04: `email_assistant`,
/// `email_summary`, `ticket_draft`, `ticket_learn` — those four, and no others). A step that does
/// not appear here spends nothing, which is why the cadence screen can state the divide plainly.
fn ai_steps() -> Value {
    json!([
        {
            "feature": "email_assistant",
            "name": "Ask about your mail / draft a reply",
            "where": "AI Assistant",
            "why": "Working out what a person meant and writing an answer is judgement; a rule cannot do it."
        },
        {
            "feature": "email_summary",
            "name": "Summarise an email thread",
            "where": "Shared Inbox → Summarise",
            "why": "Reading a thread and saying what the sender wants is judgement."
        },
        {
            "feature": "ticket_draft",
            "name": "Draft a support reply",
            "where": "Support Tickets → Draft reply",
            "why": "Writing a reply in your own voice needs the model."
        },
        {
            "feature": "ticket_learn",
            "name": "Learn from resolved tickets",
            "where": "Support Tickets → Knowledge",
            "why": "Turning past answers into a knowledge article is summarising, not matching."
        }
    ])
}

/// What a step watches and what it does, in the customer's words — derived from the stored config,
/// so a retimed step's sentence moves with the number instead of lying about it.
fn describe(step: &str, cfg: &Value) -> (String, String) {
    match step {
        "new_lead" => (
            "A new contact is created".to_string(),
            "A task appears for a person to call them today".to_string(),
        ),
        "no_reply_3d" => {
            let days = cfg
                .get("delay_minutes")
                .and_then(|v| v.as_i64())
                .map(|m| (m / 1440).max(1))
                .unwrap_or(3);
            (
                format!("{days} day(s) after a new contact, if they have not replied"),
                "A task appears to send a nudge".to_string(),
            )
        }
        "email_opened" => (
            "Your email tool reports that a contact opened your email".to_string(),
            "A task appears to follow up while it is fresh".to_string(),
        ),
        "quiet_30d" => {
            let days = cfg.get("days").and_then(|v| v.as_i64()).unwrap_or(30);
            (
                format!("A contact has had no activity for {days} days"),
                "A task appears to try a win-back".to_string(),
            )
        }
        _ => (
            "Its own trigger".to_string(),
            "The action it was seeded with".to_string(),
        ),
    }
}

/// GET /api/cadence
pub async fn get_cadence(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let rows = sqlx::query(
        "SELECT id, name, description, trigger_type, trigger_config, is_active, \
                COALESCE(execution_count, 0) AS execution_count, last_executed_at \
           FROM automation_rules \
          WHERE tenant_id = $1 AND trigger_config->>'default_cadence' = 'true' \
          ORDER BY created_at",
    )
    .bind(t)
    .fetch_all(&s.db)
    .await?;

    let mut steps = Vec::new();
    let mut present: Vec<String> = Vec::new();
    let mut runs_total: i64 = 0;
    for row in &rows {
        let cfg: Value = row.try_get("trigger_config").unwrap_or(json!({}));
        let step: String = cfg
            .get("cadence_step")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        present.push(step.clone());
        let (when, then) = describe(&step, &cfg);
        let count: i32 = row.try_get("execution_count").unwrap_or(0);
        runs_total += count as i64;
        steps.push(json!({
            "id": row.try_get::<Uuid, _>("id").ok(),
            "step": step,
            "name": row.try_get::<String, _>("name").unwrap_or_default(),
            "description": row.try_get::<Option<String>, _>("description").ok().flatten(),
            "when": when,
            "then": then,
            "trigger_type": row.try_get::<String, _>("trigger_type").unwrap_or_default(),
            "is_active": row.try_get::<bool, _>("is_active").unwrap_or(true),
            "runs": count,
            "last_run_at": row.try_get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_executed_at").ok().flatten(),
            // THE COST SHAPE, PER STEP (David, 2026-12-04): every seeded step is a rule, so this is
            // a constant today — and it is stated on the row rather than implied, because a future
            // judgement step must be visible as one the moment it is added.
            "uses_ai": false
        }));
    }

    // The queue is the evidence a wait is actually waiting: a no-reply nudge three days out is a
    // real row, not a promise.
    let rule_ids: Vec<Uuid> = rows
        .iter()
        .filter_map(|r| r.try_get::<Uuid, _>("id").ok())
        .collect();
    let recent = sqlx::query(
        "SELECT da.id, da.entity_id, da.execute_at, da.executed, da.cancelled, da.condition_type, \
                da.created_at, c.first_name, c.last_name, c.email \
           FROM delayed_actions da \
           LEFT JOIN contacts c ON c.id = da.entity_id AND c.tenant_id = da.tenant_id \
          WHERE da.tenant_id = $1 AND da.source_rule_id = ANY($2) \
          ORDER BY da.created_at DESC LIMIT 12",
    )
    .bind(t)
    .bind(&rule_ids)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();

    let recent_json: Vec<Value> = recent
        .iter()
        .map(|r| {
            let first: Option<String> = r.try_get("first_name").ok().flatten();
            let last: Option<String> = r.try_get("last_name").ok().flatten();
            let email: Option<String> = r.try_get("email").ok().flatten();
            let who = [first, last]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            let who = if who.trim().is_empty() {
                email.unwrap_or_default()
            } else {
                who
            };
            let executed: bool = r.try_get("executed").unwrap_or(false);
            let cancelled: bool = r.try_get("cancelled").unwrap_or(false);
            json!({
                "id": r.try_get::<Uuid, _>("id").ok(),
                "contact": who,
                "execute_at": r.try_get::<chrono::DateTime<chrono::Utc>, _>("execute_at").ok(),
                "state": if executed { "done" } else if cancelled { "cancelled" } else { "waiting" },
                "condition": r.try_get::<Option<String>, _>("condition_type").ok().flatten(),
            })
        })
        .collect();

    let missing: Vec<&str> = EXPECTED_STEPS
        .iter()
        .copied()
        .filter(|s| !present.iter().any(|p| p == s))
        .collect();

    // Does this account hold its OWN model key? The BYOK sentence on the screen is about the
    // customer's own key, so the screen must know whether one is present rather than assume it.
    let own_keys: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM provider_keys \
          WHERE tenant_id = $1 AND is_active AND api_key <> '' \
            AND lower(provider) IN ('deepseek', 'openai', 'anthropic', 'claude')",
    )
    .bind(t)
    .fetch_one(&s.db)
    .await
    .unwrap_or(0);

    Ok(Json(json!({
        "cadence": {
            "on_by_default": true,
            "steps": steps,
            "recent": recent_json,
            "runs_total": runs_total,
            "missing_steps": missing,
            "ai": {
                "steps": ai_steps(),
                "own_key": own_keys > 0,
                "own_key_count": own_keys,
                // The model call site's own words (ai::handlers::NO_AI_KEY_SENTENCE) so the screen
                // and the failure sentence agree instead of describing the same state two ways.
                "no_key_sentence": crate::ai::handlers::NO_AI_KEY_SENTENCE,
            },
            "sentiment": {
                // The truthful contrast for the "why a rule instead of AI" half: the support
                // ticket tone gives the SAME kind of answer a model would, from words, at no cost.
                "name": "Ticket sentiment (angry / frustrated / calm)",
                "uses_ai": false,
                "how": "word matches on the message — no model call"
            }
        }
    })))
}

#[derive(Debug, Deserialize)]
pub struct UpdateStep {
    pub is_active: Option<bool>,
    pub days: Option<i64>,
}

/// PATCH /api/cadence/steps/:id — retime or pause ONE default step.
pub async fn update_step(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(r): Json<UpdateStep>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let row = sqlx::query(
        "SELECT trigger_config, is_active FROM automation_rules \
          WHERE id = $1 AND tenant_id = $2 AND trigger_config->>'default_cadence' = 'true'",
    )
    .bind(id)
    .bind(t)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| {
        AppError::NotFound(
            "That is not one of the default cadence steps. Your own rules are edited in the \
             Automation rules list."
                .into(),
        )
    })?;

    let mut cfg: Value = row.try_get("trigger_config").unwrap_or(json!({}));
    let step = cfg
        .get("cadence_step")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    if let Some(days) = r.days {
        if !(1..=90).contains(&days) {
            return Err(AppError::Validation(
                "Choose a wait between 1 and 90 days.".into(),
            ));
        }
        let obj = cfg.as_object_mut().ok_or(AppError::Validation(
            "This step's settings are unreadable.".into(),
        ))?;
        match step.as_str() {
            "no_reply_3d" => {
                obj.insert("delay_minutes".into(), json!(days * 1440));
            }
            "quiet_30d" => {
                obj.insert("days".into(), json!(days));
                obj.insert("recheck_days".into(), json!(days));
            }
            _ => {
                return Err(AppError::Validation(
                    "This step runs the moment its event happens, so there is no wait to change."
                        .into(),
                ))
            }
        }
    }

    let mut tx = s.db.begin().await?;
    let updated = sqlx::query(
        "UPDATE automation_rules \
            SET trigger_config = $1, \
                is_active = COALESCE($2, is_active), \
                updated_at = NOW() \
          WHERE id = $3 AND tenant_id = $4 \
            AND trigger_config->>'default_cadence' = 'true' \
          RETURNING is_active",
    )
    .bind(&cfg)
    .bind(r.is_active)
    .bind(id)
    .bind(t)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::NotFound("Cadence step not found".into()))?;
    let now_active: bool = updated.try_get("is_active").unwrap_or(true);

    // PAUSE CANCELS WHAT THE STEP HAS WAITING, exactly as pausing a customer rule does — a three-
    // day nudge that still fires after "paused" would make the screen a lie.
    let cancelled = if now_active {
        0
    } else {
        crate::automation::handlers::cancel_pending_for_rule(&mut *tx, t, id).await?
    };
    tx.commit().await?;

    Ok(Json(json!({
        "id": id,
        "step": step,
        "is_active": now_active,
        "cancelled_pending": cancelled
    })))
}

/// POST /api/cadence/steps/restore — put back any default step the customer deleted.
pub async fn restore_steps(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let t = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let added = crate::automation::defaults::seed_default_cadence_pool(&s.db, t).await?;
    Ok(Json(json!({ "added": added })))
}
