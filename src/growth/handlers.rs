//! The console/key routes for the growth tools. Every statement binds the caller's own workspace
//! (`claims.aid`), so a foreign id answers not_found rather than writing into another account.

use super::capture::{self, Attribution};
use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

fn tenant_of(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

// ── 2. next-best-action on a deal ────────────────────────────────────────────────────────────

#[derive(sqlx::FromRow)]
struct DealState {
    id: Uuid,
    name: String,
    value: Option<f64>,
    probability: Option<i32>,
    is_won: bool,
    is_lost: bool,
    stage_name: String,
    stage_position: i32,
    last_activity_at: DateTime<Utc>,
    stage_entered_at: DateTime<Utc>,
    contact_id: Option<Uuid>,
    contact_name: Option<String>,
    contact_email: Option<String>,
    score: Option<i32>,
    open_tasks: i64,
    opens: i64,
    clicks: i64,
}

pub async fn next_best_action(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let d = sqlx::query_as::<_, DealState>(
        "SELECT o.id, o.name, o.value::float8 AS value, o.probability, o.is_won, o.is_lost,
                s.name AS stage_name, s.position AS stage_position,
                o.last_activity_at, o.stage_entered_at, o.contact_id,
                NULLIF(btrim(concat_ws(' ', c.first_name, c.last_name)), '') AS contact_name,
                c.email AS contact_email, c.score,
                (SELECT count(*) FROM tasks t WHERE t.tenant_id = o.tenant_id
                   AND t.contact_id = o.contact_id AND t.status = 'open') AS open_tasks,
                (SELECT count(*) FROM outbound_messages m WHERE m.tenant_id = o.tenant_id
                   AND m.contact_id = o.contact_id AND m.opened_at IS NOT NULL) AS opens,
                (SELECT count(*) FROM outbound_messages m WHERE m.tenant_id = o.tenant_id
                   AND m.contact_id = o.contact_id AND m.clicked_at IS NOT NULL) AS clicks
         FROM opportunities o
         JOIN pipeline_stages s ON s.id = o.stage_id
         LEFT JOIN contacts c ON c.id = o.contact_id AND c.tenant_id = o.tenant_id
         WHERE o.id = $1 AND o.tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Deal not found".to_string()))?;

    let now = Utc::now();
    let days_in_stage = (now - d.stage_entered_at).num_days().max(0);
    let days_since_touch = (now - d.last_activity_at).num_days().max(0);
    let score = d.score.unwrap_or(0);

    // The rules are ordered by what earns money first: a hand that clicked is warmer than a stage
    // that is old, and a hot lead outranks both. Each answer names the numbers it decided on.
    let (action, title, reason, urgency) = if d.is_won {
        (
            "start_onboarding",
            "Send the onboarding sequence",
            "The deal is won — the first onboarding message is the next move.".to_string(),
            "high",
        )
    } else if d.is_lost {
        (
            "set_revisit",
            "Book a revisit date",
            "The deal is lost. Put a date on when to try again so it does not go quiet."
                .to_string(),
            "low",
        )
    } else if d.clicks > 0 && days_since_touch >= 3 {
        (
            "call_now",
            "Call them today",
            format!(
                "They clicked a link {} time(s) and nobody has touched the deal in {} day(s).",
                d.clicks, days_since_touch
            ),
            "high",
        )
    } else if score >= 70 {
        (
            "call_now",
            "Call this lead today",
            format!(
                "Lead score is {score} (hot) and the deal has sat {} day(s) since the last touch.",
                days_since_touch
            ),
            "high",
        )
    } else if d.open_tasks == 0 && days_in_stage >= 14 {
        (
            "add_task",
            "Put a follow-up on the calendar",
            format!(
                "No open task, and the deal has been in {} for {} day(s).",
                d.stage_name, days_in_stage
            ),
            "medium",
        )
    } else if d.opens > 0 && days_since_touch >= 7 {
        (
            "follow_up_email",
            "Send a short follow-up",
            format!(
                "They opened a message {} time(s) but there has been no touch for {} day(s).",
                d.opens, days_since_touch
            ),
            "medium",
        )
    } else if days_since_touch >= 14 {
        (
            "follow_up_email",
            "Break the silence",
            format!(
                "Nothing has touched this deal for {} day(s).",
                days_since_touch
            ),
            "medium",
        )
    } else {
        (
            "wait",
            "Nothing needed today",
            format!(
                "Touched {} day(s) ago, {} day(s) in {}, {score} score. Wait for the next signal.",
                days_since_touch, days_in_stage, d.stage_name
            ),
            "low",
        )
    };

    Ok(Json(json!({
        "deal": {
            "id": d.id, "name": d.name, "value": d.value, "probability": d.probability,
            "stage": d.stage_name, "stage_position": d.stage_position,
            "contact_id": d.contact_id, "contact_name": d.contact_name,
            "contact_email": d.contact_email,
        },
        "recommendation": { "action": action, "title": title, "reason": reason, "urgency": urgency },
        "inputs": {
            "days_since_last_touch": days_since_touch,
            "days_in_stage": days_in_stage,
            "open_tasks": d.open_tasks,
            "email_opens": d.opens,
            "link_clicks": d.clicks,
            "lead_score": score,
        }
    })))
}

// ── 3. keyword reply triggers ────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct CreateTrigger {
    pub keyword: String,
    pub tag_id: Option<Uuid>,
    pub stage_id: Option<Uuid>,
    pub reply_subject: Option<String>,
    pub reply_body: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTrigger {
    pub keyword: Option<String>,
    pub tag_id: Option<Uuid>,
    pub stage_id: Option<Uuid>,
    pub reply_subject: Option<String>,
    pub reply_body: Option<String>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct EvaluateTrigger {
    pub contact_id: Uuid,
    pub text: String,
}

pub async fn list_keyword_triggers(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let rows: Vec<(
        Uuid,
        String,
        Option<Uuid>,
        Option<Uuid>,
        Option<String>,
        Option<String>,
        bool,
        i32,
    )> = sqlx::query_as(
        "SELECT id, keyword, tag_id, stage_id, reply_subject, reply_body, is_active, times_fired
             FROM keyword_triggers WHERE tenant_id = $1 ORDER BY keyword",
    )
    .bind(tenant)
    .fetch_all(&state.db)
    .await?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, keyword, tag_id, stage_id, reply_subject, reply_body, is_active, times_fired)| {
                json!({
                    "id": id, "keyword": keyword, "tag_id": tag_id, "stage_id": stage_id,
                    "reply_subject": reply_subject, "reply_body": reply_body,
                    "is_active": is_active, "times_fired": times_fired,
                })
            },
        )
        .collect();
    Ok(Json(json!({ "triggers": out })))
}

async fn owns_tag(state: &AppState, tenant: Uuid, tag_id: Uuid) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM tags WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(tag_id)
    .bind(tenant)
    .fetch_one(&state.db)
    .await?)
}

async fn owns_stage(state: &AppState, tenant: Uuid, stage_id: Uuid) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM pipeline_stages s JOIN pipelines p ON p.id = s.pipeline_id
                       WHERE s.id = $1 AND p.tenant_id = $2)",
    )
    .bind(stage_id)
    .bind(tenant)
    .fetch_one(&state.db)
    .await?)
}

pub async fn create_keyword_trigger(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<CreateTrigger>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let keyword = req.keyword.trim().to_string();
    if keyword.is_empty() {
        return Err(AppError::Validation("keyword is required".into()));
    }
    if let Some(tag_id) = req.tag_id {
        if !owns_tag(&state, tenant, tag_id).await? {
            return Err(AppError::NotFound("Tag not found".to_string()));
        }
    }
    if let Some(stage_id) = req.stage_id {
        if !owns_stage(&state, tenant, stage_id).await? {
            return Err(AppError::NotFound("Stage not found".to_string()));
        }
    }
    let id = Uuid::new_v4();
    let row: (
        Uuid,
        String,
        Option<Uuid>,
        Option<Uuid>,
        Option<String>,
        Option<String>,
        bool,
    ) = sqlx::query_as(
        "INSERT INTO keyword_triggers
                (id, tenant_id, keyword, tag_id, stage_id, reply_subject, reply_body)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (tenant_id, keyword) DO UPDATE SET
                tag_id = EXCLUDED.tag_id, stage_id = EXCLUDED.stage_id,
                reply_subject = EXCLUDED.reply_subject, reply_body = EXCLUDED.reply_body,
                is_active = true, updated_at = NOW()
             RETURNING id, keyword, tag_id, stage_id, reply_subject, reply_body, is_active",
    )
    .bind(id)
    .bind(tenant)
    .bind(&keyword)
    .bind(req.tag_id)
    .bind(req.stage_id)
    .bind(req.reply_subject.as_deref())
    .bind(req.reply_body.as_deref())
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": row.0, "keyword": row.1, "tag_id": row.2, "stage_id": row.3,
            "reply_subject": row.4, "reply_body": row.5, "is_active": row.6,
        })),
    ))
}

pub async fn update_keyword_trigger(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateTrigger>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    if let Some(tag_id) = req.tag_id {
        if !owns_tag(&state, tenant, tag_id).await? {
            return Err(AppError::NotFound("Tag not found".to_string()));
        }
    }
    if let Some(stage_id) = req.stage_id {
        if !owns_stage(&state, tenant, stage_id).await? {
            return Err(AppError::NotFound("Stage not found".to_string()));
        }
    }
    let r = sqlx::query(
        "UPDATE keyword_triggers SET
            keyword = COALESCE($3, keyword),
            tag_id = COALESCE($4, tag_id),
            stage_id = COALESCE($5, stage_id),
            reply_subject = COALESCE($6, reply_subject),
            reply_body = COALESCE($7, reply_body),
            is_active = COALESCE($8, is_active),
            updated_at = NOW()
         WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .bind(
        req.keyword
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    )
    .bind(req.tag_id)
    .bind(req.stage_id)
    .bind(req.reply_subject.as_deref())
    .bind(req.reply_body.as_deref())
    .bind(req.is_active)
    .execute(&state.db)
    .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound("Trigger not found".to_string()));
    }
    Ok(Json(json!({ "id": id, "updated": true })))
}

pub async fn delete_keyword_trigger(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let r = sqlx::query("DELETE FROM keyword_triggers WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&state.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound("Trigger not found".to_string()));
    }
    Ok(Json(json!({ "deleted": true })))
}

pub async fn evaluate_keyword_trigger(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<EvaluateTrigger>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let owned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM contacts WHERE id = $1 AND tenant_id = $2)",
    )
    .bind(req.contact_id)
    .bind(tenant)
    .fetch_one(&state.db)
    .await?;
    if !owned {
        return Err(AppError::NotFound("Contact not found".to_string()));
    }
    let fired = capture::fire_triggers(&state.db, tenant, req.contact_id, &req.text).await?;
    Ok(Json(json!({ "fired": fired, "count": fired.len() })))
}

// ── 4. enrichment ───────────────────────────────────────────────────────────────────────────

pub async fn enrich_contact(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let out = capture::enrich_contact(&state.db, tenant, contact_id).await?;
    Ok(Json(json!({
        "contact_id": contact_id,
        "domain": out.domain,
        "website": out.website,
        "industry": out.industry,
        "size": out.size,
        "filled": out.filled,
        "kept": out.kept,
    })))
}

// ── 5. AI fit scoring ───────────────────────────────────────────────────────────────────────

pub async fn fit_contact(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    #[derive(sqlx::FromRow)]
    struct Row {
        first_name: String,
        last_name: String,
        title: Option<String>,
        company: Option<String>,
        notes: Option<String>,
        metadata: Value,
        score: i32,
    }
    let c = sqlx::query_as::<_, Row>(
        "SELECT first_name, last_name, title, company, notes,
                COALESCE(metadata, '{}'::jsonb) AS metadata, COALESCE(score, 0) AS score
         FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Contact not found".to_string()))?;

    let text = format!(
        "{} {} {} {} {}",
        c.title.clone().unwrap_or_default(),
        c.company.clone().unwrap_or_default(),
        c.notes.clone().unwrap_or_default(),
        c.metadata
            .get("answers")
            .map(|v| v.to_string())
            .unwrap_or_default(),
        c.metadata.to_string()
    )
    .to_lowercase();

    let mut points = 0i32;
    let mut signals: Vec<String> = Vec::new();
    let hit =
        |needles: &[&str], label: &str, pts: i32, points: &mut i32, signals: &mut Vec<String>| {
            if needles.iter().any(|n| text.contains(n)) {
                *points += pts;
                signals.push(format!("{label} ({pts:+})"));
            }
        };
    hit(
        &["budget", "pricing", "price", "cost"],
        "budget discussed",
        8,
        &mut points,
        &mut signals,
    );
    hit(
        &[
            "urgent",
            "asap",
            "this week",
            "this month",
            "deadline",
            "ready to start",
        ],
        "timeline is urgent",
        8,
        &mut points,
        &mut signals,
    );
    hit(
        &["demo", "call", "meeting", "quote", "proposal"],
        "asked for a conversation",
        6,
        &mut points,
        &mut signals,
    );
    hit(
        &[
            "not interested",
            "no budget",
            "later",
            "unsubscribe",
            "not now",
        ],
        "said not now",
        -10,
        &mut points,
        &mut signals,
    );

    let title = c.title.clone().unwrap_or_default().to_lowercase();
    if [
        "owner",
        "founder",
        "ceo",
        "cto",
        "head",
        "director",
        "vp",
        "president",
    ]
    .iter()
    .any(|w| title.contains(w))
    {
        points += 8;
        signals.push("decision-maker title (+8)".to_string());
    }
    // Capture answers, when a form or a sibling app supplied them.
    if let Some(employees) = c
        .metadata
        .get("employees")
        .or_else(|| c.metadata.get("company_size"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
    {
        if employees >= 50 {
            points += 5;
            signals.push(format!("{employees} employees (+5)"));
        }
    }
    if c.metadata.get("industry").and_then(Value::as_str).is_some() {
        points += 4;
        signals.push("industry known (+4)".to_string());
    }
    points = points.clamp(-20, 40);

    let previous = c.score;
    let new_score = (previous + points).max(0);
    let category = crate::scoring::models::score_category(new_score);
    let reason = if signals.is_empty() {
        format!("Fit {points:+}: nothing in the record moved the score.")
    } else {
        format!("Fit {points:+}: {}.", signals.join(", "))
    };

    // The score of record is `scores.total_score` (the engine's table); `contacts.score` is the
    // mirror the console list reads. Both move together, and the history row carries the reason.
    sqlx::query(
        "INSERT INTO scores (id, tenant_id, contact_id, total_score, category, last_event_type,
                             last_event_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, 'ai_fit', NOW(), NOW())
         ON CONFLICT (contact_id) DO UPDATE SET
            total_score = EXCLUDED.total_score, category = EXCLUDED.category,
            last_event_type = 'ai_fit', last_event_at = NOW(), updated_at = NOW()",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(contact_id)
    .bind(new_score)
    .bind(category)
    .execute(&state.db)
    .await?;
    sqlx::query(
        "INSERT INTO score_history
            (id, contact_id, rule_id, points, previous_score, new_score, reason, event_type)
         VALUES ($1, $2, NULL, $3, $4, $5, $6, 'ai_fit')",
    )
    .bind(Uuid::new_v4())
    .bind(contact_id)
    .bind(points)
    .bind(previous)
    .bind(new_score)
    .bind(&reason)
    .execute(&state.db)
    .await?;
    sqlx::query(
        "UPDATE contacts SET score = $1, score_category = $2, updated_at = NOW()
         WHERE id = $3 AND tenant_id = $4",
    )
    .bind(new_score)
    .bind(category)
    .bind(contact_id)
    .bind(tenant)
    .execute(&state.db)
    .await?;
    sqlx::query(
        "INSERT INTO fit_scores (id, tenant_id, contact_id, points, reason, signals)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(contact_id)
    .bind(points)
    .bind(&reason)
    .bind(json!(signals))
    .execute(&state.db)
    .await?;

    crate::milestones::service::on_score(&state.db, tenant, contact_id, previous, new_score).await;
    // The engine's own consequences still apply: a hot-lead task, thresholds, and the lists.
    if let Err(e) = crate::tasks::writer::generate_hot_lead_task(
        &state.db, tenant, contact_id, previous, new_score,
    )
    .await
    {
        tracing::warn!(error = %e, "fit score saved, but the hot-lead task could not be written");
    }
    let _ = crate::scoring::engine::apply_thresholds(
        &state.db, tenant, contact_id, new_score, category,
    )
    .await;
    crate::lists::evaluator::refresh_dynamic_lists(&state.db, tenant).await;

    Ok(Json(json!({
        "contact_id": contact_id,
        "name": format!("{} {}", c.first_name, c.last_name),
        "points": points,
        "previous_score": previous,
        "score": new_score,
        "category": category,
        "reason": reason,
    })))
}

// ── 6. AI-drafted outreach ──────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct DraftRequest {
    pub contact_id: Uuid,
    /// `first_touch` (default) or `onboarding`.
    pub kind: Option<String>,
}

pub async fn draft_outreach(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<DraftRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let kind = req.kind.unwrap_or_else(|| "first_touch".to_string());
    if kind != "first_touch" && kind != "onboarding" {
        return Err(AppError::Validation(
            "kind must be first_touch or onboarding".into(),
        ));
    }
    #[derive(sqlx::FromRow)]
    struct Row {
        first_name: String,
        company: Option<String>,
        title: Option<String>,
        city: Option<String>,
        score: i32,
        industry: Option<String>,
    }
    let c = sqlx::query_as::<_, Row>(
        "SELECT first_name, company, title, city, COALESCE(score, 0) AS score,
                COALESCE(metadata->>'enrich_industry', metadata->>'industry') AS industry
         FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(req.contact_id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Contact not found".to_string()))?;

    let company = c
        .company
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "your business".to_string());
    let what = c
        .industry
        .clone()
        .unwrap_or_else(|| "what you do".to_string());
    let first = c.first_name.clone();
    let place = c
        .city
        .clone()
        .filter(|v| !v.trim().is_empty())
        .map(|v| format!(" in {v}"))
        .unwrap_or_default();
    // The contact's own title makes the first touch read like it was written for them; absent, the
    // sentence simply has one fewer clause.
    let role = c
        .title
        .clone()
        .filter(|v| !v.trim().is_empty())
        .map(|v| format!(", {v} at {company}"))
        .unwrap_or_default();

    let drafts: Vec<(i32, String, String)> = if kind == "first_touch" {
        vec![(
            1,
            format!("{first}, a quick idea for {company}"),
            format!(
                "Hi {first},\n\nI came across {company}{place}{role} and had one thought about {what}.\n\n\
                 Most teams I speak to at your stage lose the first follow-up, not the first lead — \
                 the enquiry arrives, everyone is busy, and it goes cold. We fix that one step: every \
                 new lead gets an owner, a due date and a next action the same day.\n\n\
                 Worth a 15-minute look? I can show you the exact flow on your own pipeline.\n\n\
                 Best,\n"
            ),
        )]
    } else {
        vec![
            (
                1,
                format!("Welcome aboard, {first} — your first three steps"),
                format!(
                    "Hi {first},\n\nWelcome — good to have {company} on board.\n\n\
                     Here is the shortest path to value:\n\
                     1. Import (or forward) your open leads so nothing is only in an inbox.\n\
                     2. Set the follow-up rule: a new lead must have an owner and a due date.\n\
                     3. Pick one report you will actually read each Friday.\n\n\
                     I will check in in two days; reply here any time.\n\nBest,\n"
                ),
            ),
            (
                2,
                format!("{first} — two things to switch on today"),
                format!(
                    "Hi {first},\n\nTwo five-minute settings that do the heavy lifting for {company}:\n\n\
                     - The hot-lead bar: when a lead's score crosses it, a follow-up task is created \
                     automatically, with an owner and a date.\n\
                     - The reply trigger: a word in a customer's reply can apply a tag or move the \
                     deal, so nobody has to remember.\n\n\
                     Reply if you want me to walk through either.\n\nBest,\n"
                ),
            ),
            (
                3,
                format!("{first}, how is week one going?"),
                format!(
                    "Hi {first},\n\nChecking in — is the pipeline showing the leads you expected?\n\n\
                     If anything looks wrong, send me one example and I will trace it through with you.\n\n\
                     Best,\n"
                ),
            ),
        ]
    };

    let mut created = Vec::new();
    for (step, subject, body) in drafts {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO outreach_drafts
                (id, tenant_id, contact_id, kind, step, subject, body)
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
        )
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(req.contact_id)
        .bind(&kind)
        .bind(step)
        .bind(&subject)
        .bind(&body)
        .fetch_one(&state.db)
        .await?;
        created.push(json!({"id": id, "step": step, "subject": subject, "status": "draft"}));
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({"kind": kind, "drafts": created, "score_seen": c.score})),
    ))
}

pub async fn list_drafts(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let contact_id = match q.get("contact_id").and_then(|v| Uuid::parse_str(v).ok()) {
        Some(id) => id,
        None => return Err(AppError::Validation("contact_id is required".into())),
    };
    let rows: Vec<(
        Uuid,
        String,
        i32,
        String,
        String,
        String,
        Option<DateTime<Utc>>,
    )> = sqlx::query_as(
        "SELECT id, kind, step, subject, body, status, approved_at
         FROM outreach_drafts WHERE tenant_id = $1 AND contact_id = $2
         ORDER BY created_at DESC LIMIT 100",
    )
    .bind(tenant)
    .bind(contact_id)
    .fetch_all(&state.db)
    .await?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(|(id, kind, step, subject, body, status, approved_at)| {
            json!({"id": id, "kind": kind, "step": step, "subject": subject, "body": body,
                   "status": status, "approved_at": approved_at})
        })
        .collect();
    Ok(Json(json!({"drafts": out})))
}

/// A person approves the draft — that is the only path that queues a message.
pub async fn approve_draft(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT d.contact_id, d.subject, d.body, d.status
         FROM outreach_drafts d WHERE d.id = $1 AND d.tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?;
    let (contact_id, subject, body, status) =
        row.ok_or_else(|| AppError::NotFound("Draft not found".to_string()))?;
    if status != "draft" {
        return Err(AppError::Conflict(format!(
            "This draft is already {status}; only a draft can be approved"
        )));
    }
    let to: Option<String> =
        sqlx::query_scalar("SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2")
            .bind(contact_id)
            .bind(tenant)
            .fetch_optional(&state.db)
            .await?
            .flatten();
    let to = to
        .filter(|e| e.contains('@'))
        .ok_or_else(|| AppError::Validation("This contact has no email address".into()))?;
    let msg_id = capture::queue_mail(&state.db, tenant, &to, &subject, &body).await?;
    let approved_by = Uuid::parse_str(&claims.sub).ok();
    sqlx::query(
        "UPDATE outreach_drafts SET status = 'queued', approved_by = $1, approved_at = NOW(),
                                    queued_message_id = $2, updated_at = NOW()
         WHERE id = $3 AND tenant_id = $4",
    )
    .bind(approved_by)
    .bind(msg_id)
    .bind(id)
    .bind(tenant)
    .execute(&state.db)
    .await?;
    Ok(Json(
        json!({"id": id, "status": "queued", "message_id": msg_id, "to": to}),
    ))
}

pub async fn discard_draft(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let r = sqlx::query(
        "UPDATE outreach_drafts SET status = 'discarded', updated_at = NOW()
         WHERE id = $1 AND tenant_id = $2 AND status = 'draft'",
    )
    .bind(id)
    .bind(tenant)
    .execute(&state.db)
    .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "Draft not found (or it is no longer a draft)".to_string(),
        ));
    }
    Ok(Json(json!({"id": id, "status": "discarded"})))
}

// ── 7. prequalification form (console side) ─────────────────────────────────────────────────

pub fn default_prequal_questions() -> Value {
    json!([
        {"key": "q1", "label": "What best describes your business?", "type": "select",
         "options": ["Agency", "SaaS", "Local service", "Retail", "Other"]},
        {"key": "q2", "label": "How many people work there?", "type": "select",
         "options": ["1-10", "11-50", "51-200", "200+"]},
        {"key": "q3", "label": "What do you want help with first?", "type": "multiselect",
         "options": ["More leads", "Follow-up", "Reviews", "Reporting"]},
        {"key": "q4", "label": "What is your monthly budget?", "type": "select",
         "options": ["Under $500", "$500-$2000", "$2000+"]},
        {"key": "q5", "label": "When do you want to start?", "type": "select",
         "options": ["Immediately", "This month", "This quarter", "Just looking"]},
        {"key": "q6", "label": "Who decides?", "type": "select",
         "options": ["Me", "My team", "Someone else"]},
        {"key": "q7", "label": "How do you track leads today?", "type": "text"},
        {"key": "q8", "label": "Anything else we should know?", "type": "text"}
    ])
}

#[derive(Debug, Deserialize)]
pub struct CreatePrequal {
    pub slug: String,
    pub title: String,
    pub questions: Option<Value>,
    pub answer_map: Option<Value>,
    pub pipeline_id: Option<Uuid>,
    pub stage_id: Option<Uuid>,
}

pub async fn list_prequal(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let rows: Vec<(Uuid, String, String, bool, i32)> = sqlx::query_as(
        "SELECT id, slug, title, is_active, submissions FROM prequal_forms
         WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(tenant)
    .fetch_all(&state.db)
    .await?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(|(id, slug, title, is_active, submissions)| {
            json!({"id": id, "slug": slug, "title": title, "is_active": is_active,
                   "submissions": submissions,
                   "public_path": format!("/api/public/growth/prequal/{slug}")})
        })
        .collect();
    Ok(Json(json!({"forms": out})))
}

pub async fn create_prequal(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<CreatePrequal>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let slug = req
        .slug
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect::<String>();
    if slug.len() < 3 {
        return Err(AppError::Validation(
            "slug needs at least three letters or digits (a-z, 0-9, -)".into(),
        ));
    }
    if let Some(stage_id) = req.stage_id {
        if !owns_stage(&state, tenant, stage_id).await? {
            return Err(AppError::NotFound("Stage not found".to_string()));
        }
    }
    let questions = req.questions.unwrap_or_else(default_prequal_questions);
    let answer_map = req.answer_map.unwrap_or_else(|| json!([]));
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO prequal_forms
            (id, tenant_id, slug, title, questions, answer_map, pipeline_id, stage_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (tenant_id, slug) DO UPDATE SET
            title = EXCLUDED.title, questions = EXCLUDED.questions,
            answer_map = EXCLUDED.answer_map, pipeline_id = EXCLUDED.pipeline_id,
            stage_id = EXCLUDED.stage_id, updated_at = NOW()
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(&slug)
    .bind(req.title.trim())
    .bind(&questions)
    .bind(&answer_map)
    .bind(req.pipeline_id)
    .bind(req.stage_id)
    .fetch_one(&state.db)
    .await
    .map_err(|e| match e {
        // `prequal_forms_slug_public` is UNIQUE on `lower(slug)` across the WHOLE platform (a public
        // form is looked up by slug alone), so two workspaces cannot share one address. Losing that
        // race — or colliding with a form whose workspace was deleted before kanban t_777c69e9 made
        // the form cascade with it — is the caller's to fix with a different address, not a 500.
        sqlx::Error::Database(db) if db.constraint() == Some("prequal_forms_slug_public") => {
            AppError::Duplicate(format!(
                "\"{slug}\" is already the public address of another account's form. Choose a different one."
            ))
        }
        other => AppError::from(other),
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": id, "slug": slug,
                    "public_path": format!("/api/public/growth/prequal/{slug}")})),
    ))
}

pub async fn get_prequal(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let row: Option<(
        Uuid,
        String,
        String,
        Value,
        Value,
        Option<Uuid>,
        Option<Uuid>,
        bool,
        i32,
    )> = sqlx::query_as(
        "SELECT id, slug, title, questions, answer_map, pipeline_id, stage_id, is_active,
                    submissions
             FROM prequal_forms WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?;
    let (id, slug, title, questions, answer_map, pipeline_id, stage_id, is_active, submissions) =
        row.ok_or_else(|| AppError::NotFound("Form not found".to_string()))?;
    Ok(Json(json!({
        "id": id, "slug": slug, "title": title, "questions": questions,
        "answer_map": answer_map, "pipeline_id": pipeline_id, "stage_id": stage_id,
        "is_active": is_active, "submissions": submissions,
        "public_path": format!("/api/public/growth/prequal/{slug}"),
    })))
}

#[derive(Debug, Deserialize)]
pub struct UpdatePrequal {
    pub title: Option<String>,
    pub questions: Option<Value>,
    pub answer_map: Option<Value>,
    pub pipeline_id: Option<Uuid>,
    pub stage_id: Option<Uuid>,
    pub is_active: Option<bool>,
}

pub async fn update_prequal(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdatePrequal>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let r = sqlx::query(
        "UPDATE prequal_forms SET
            title = COALESCE($3, title), questions = COALESCE($4, questions),
            answer_map = COALESCE($5, answer_map), pipeline_id = COALESCE($6, pipeline_id),
            stage_id = COALESCE($7, stage_id), is_active = COALESCE($8, is_active),
            updated_at = NOW()
         WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .bind(
        req.title
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    )
    .bind(req.questions.as_ref())
    .bind(req.answer_map.as_ref())
    .bind(req.pipeline_id)
    .bind(req.stage_id)
    .bind(req.is_active)
    .execute(&state.db)
    .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound("Form not found".to_string()));
    }
    Ok(Json(json!({"id": id, "updated": true})))
}

// ── 8. per-tag sync toggles ─────────────────────────────────────────────────────────────────

pub async fn list_sync_toggles(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let app = q
        .get("app")
        .cloned()
        .unwrap_or_else(|| "funnelswift".to_string());
    let rows: Vec<(Uuid, String, Option<bool>)> = sqlx::query_as(
        "SELECT t.id, t.name, o.enabled
         FROM tags t
         LEFT JOIN tag_sync_toggles o
           ON o.tenant_id = t.tenant_id AND o.app = $2 AND lower(o.tag_name) = lower(t.name)
         WHERE t.tenant_id = $1 AND COALESCE(t.is_active, true) = true
         ORDER BY t.name",
    )
    .bind(tenant)
    .bind(&app)
    .fetch_all(&state.db)
    .await?;
    let tags: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, enabled)| {
            json!({"id": id, "name": name, "enabled": enabled.unwrap_or(true)})
        })
        .collect();
    Ok(Json(json!({"app": app, "tags": tags})))
}

#[derive(Debug, Deserialize)]
pub struct SetSyncToggle {
    pub app: Option<String>,
    pub tag_name: String,
    pub enabled: bool,
}

pub async fn set_sync_toggle(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<SetSyncToggle>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let app = req.app.unwrap_or_else(|| "funnelswift".to_string());
    let name = req.tag_name.trim();
    if name.is_empty() {
        return Err(AppError::Validation("tag_name is required".into()));
    }
    let owned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tags WHERE tenant_id = $1 AND lower(name) = lower($2))",
    )
    .bind(tenant)
    .bind(name)
    .fetch_one(&state.db)
    .await?;
    if !owned {
        return Err(AppError::NotFound("Tag not found".to_string()));
    }
    sqlx::query(
        "INSERT INTO tag_sync_toggles (id, tenant_id, app, tag_name, enabled)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, app, tag_name) DO UPDATE SET
            enabled = EXCLUDED.enabled, updated_at = NOW()",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(&app)
    .bind(name)
    .bind(req.enabled)
    .execute(&state.db)
    .await?;
    Ok(Json(
        json!({"app": app, "tag_name": name, "enabled": req.enabled}),
    ))
}

// ── 9. auto city tagging ────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct CityTagRequest {
    pub contact_id: Option<Uuid>,
}

pub async fn city_tag_apply(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<CityTagRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let cfg = capture::settings(&state.db, tenant).await?;
    let ids: Vec<Uuid> = match req.contact_id {
        Some(id) => {
            let owned: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM contacts WHERE id=$1 AND tenant_id=$2)",
            )
            .bind(id)
            .bind(tenant)
            .fetch_one(&state.db)
            .await?;
            if !owned {
                return Err(AppError::NotFound("Contact not found".to_string()));
            }
            vec![id]
        }
        None => {
            sqlx::query_scalar(
                "SELECT id FROM contacts
             WHERE tenant_id = $1 AND NULLIF(btrim(city), '') IS NOT NULL
             ORDER BY created_at DESC LIMIT 500",
            )
            .bind(tenant)
            .fetch_all(&state.db)
            .await?
        }
    };
    let mut tagged = 0usize;
    let mut names: Vec<String> = Vec::new();
    for id in ids {
        if let Some(name) =
            capture::apply_city_tag(&state.db, tenant, id, &cfg.city_tag_prefix).await?
        {
            tagged += 1;
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    Ok(Json(json!({"tagged": tagged, "tags": names})))
}

// ── 10. lead-source attribution ─────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct AttributionRequest {
    pub contact_id: Uuid,
    #[serde(flatten)]
    pub attribution: Attribution,
}

pub async fn record_attribution(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<AttributionRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    capture::record_attribution(&state.db, tenant, req.contact_id, &req.attribution).await?;
    Ok(Json(
        json!({"contact_id": req.contact_id, "recorded": true}),
    ))
}

pub async fn get_attribution(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(contact_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        DateTime<Utc>,
    )> = sqlx::query_as(
        "SELECT utm_source, utm_medium, utm_campaign, utm_term, utm_content, landing_url,
                    referrer, click_id, captured_at
             FROM contact_attribution WHERE tenant_id = $1 AND contact_id = $2",
    )
    .bind(tenant)
    .bind(contact_id)
    .fetch_optional(&state.db)
    .await?;
    match row {
        None => Ok(Json(json!({"contact_id": contact_id, "attribution": null}))),
        Some((s, m, c, t, ct, l, r, k, at)) => Ok(Json(json!({
            "contact_id": contact_id,
            "attribution": {
                "utm_source": s, "utm_medium": m, "utm_campaign": c, "utm_term": t,
                "utm_content": ct, "landing_url": l, "referrer": r, "click_id": k,
                "captured_at": at,
            }
        }))),
    }
}

// ── 11. recurring task templates ───────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct TemplateRequest {
    pub name: String,
    pub cadence: String,
    /// A list of items: a string is a task title; `{title, priority, due_in_days}` is a task.
    pub items: Value,
    pub assignee_id: Option<Uuid>,
    pub next_run_on: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TemplateUpdate {
    pub name: Option<String>,
    pub cadence: Option<String>,
    pub items: Option<Value>,
    pub assignee_id: Option<Uuid>,
    pub next_run_on: Option<String>,
    pub is_active: Option<bool>,
}

fn valid_cadence(c: &str) -> bool {
    matches!(c, "daily" | "weekly" | "monthly")
}

pub async fn list_templates(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let rows: Vec<(
        Uuid,
        String,
        String,
        Value,
        Option<Uuid>,
        NaiveDate,
        bool,
        i32,
        Option<DateTime<Utc>>,
    )> = sqlx::query_as(
        "SELECT id, name, cadence, items, assignee_id, next_run_on, is_active, runs, last_run_at
             FROM task_templates WHERE tenant_id = $1 ORDER BY name",
    )
    .bind(tenant)
    .fetch_all(&state.db)
    .await?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, name, cadence, items, assignee, next, active, runs, last)| {
                json!({"id": id, "name": name, "cadence": cadence, "items": items,
                   "assignee_id": assignee, "next_run_on": next, "is_active": active,
                   "runs": runs, "last_run_at": last})
            },
        )
        .collect();
    Ok(Json(json!({"templates": out})))
}

pub async fn create_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<TemplateRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(AppError::Validation("name is required".into()));
    }
    if !valid_cadence(req.cadence.trim()) {
        return Err(AppError::Validation(
            "cadence must be daily, weekly or monthly".into(),
        ));
    }
    if !req.items.is_array() {
        return Err(AppError::Validation(
            "items must be a list of task titles".into(),
        ));
    }
    let next = match req.next_run_on.as_deref() {
        Some(raw) => NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").map_err(|_| {
            AppError::Validation("next_run_on must be a date like 2026-12-05".into())
        })?,
        None => Utc::now().date_naive(),
    };
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO task_templates
            (id, tenant_id, name, cadence, items, assignee_id, next_run_on)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id, name) DO UPDATE SET
            cadence = EXCLUDED.cadence, items = EXCLUDED.items,
            assignee_id = EXCLUDED.assignee_id, next_run_on = EXCLUDED.next_run_on,
            is_active = true, updated_at = NOW()
         RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(name)
    .bind(req.cadence.trim())
    .bind(&req.items)
    .bind(req.assignee_id)
    .bind(next)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": id, "name": name, "next_run_on": next})),
    ))
}

pub async fn update_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<TemplateUpdate>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let next = match req.next_run_on.as_deref() {
        None => None,
        Some(raw) => Some(
            NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").map_err(|_| {
                AppError::Validation("next_run_on must be a date like 2026-12-05".into())
            })?,
        ),
    };
    if let Some(c) = req.cadence.as_deref() {
        if !valid_cadence(c) {
            return Err(AppError::Validation(
                "cadence must be daily, weekly or monthly".into(),
            ));
        }
    }
    let r = sqlx::query(
        "UPDATE task_templates SET
            name = COALESCE($3, name), cadence = COALESCE($4, cadence),
            items = COALESCE($5, items), assignee_id = COALESCE($6, assignee_id),
            next_run_on = COALESCE($7, next_run_on), is_active = COALESCE($8, is_active),
            updated_at = NOW()
         WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .bind(req.name.as_deref().map(str::trim).filter(|v| !v.is_empty()))
    .bind(req.cadence.as_deref().map(str::trim))
    .bind(req.items.as_ref())
    .bind(req.assignee_id)
    .bind(next)
    .bind(req.is_active)
    .execute(&state.db)
    .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound("Template not found".to_string()));
    }
    Ok(Json(json!({"id": id, "updated": true})))
}

pub async fn delete_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let r = sqlx::query("DELETE FROM task_templates WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant)
        .execute(&state.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound("Template not found".to_string()));
    }
    // OPEN tasks this checklist already generated go with it. Their `source_key` names a template
    // that no longer exists, so nothing can ever close or re-run them, and the Tasks list has no
    // bulk delete: they simply sit there and turn overdue (measured 2026-12-05 on the operator
    // workspace — five deleted checklists had left ten open, overdue tasks that read as real work).
    // COMPLETED tasks are history and stay; only the open ones nobody asked for are removed.
    let key = format!("template:{id}:%");
    let removed = sqlx::query(
        "DELETE FROM tasks \
          WHERE tenant_id = $1 AND source = 'template' AND status = 'open' \
            AND source_key LIKE $2",
    )
    .bind(tenant)
    .bind(&key)
    .execute(&state.db)
    .await?
    .rows_affected();
    Ok(Json(json!({"deleted": true, "tasks_removed": removed})))
}

/// Materialise ONE run of a template: a task per item, then advance the date by the cadence.
/// The generation key makes a second run on the same date a no-op, so a retry cannot duplicate work.
pub async fn run_template_row(
    db: &sqlx::PgPool,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<(NaiveDate, usize)>, AppError> {
    let row: Option<(String, String, Value, Option<Uuid>, NaiveDate, bool)> = sqlx::query_as(
        "SELECT name, cadence, items, assignee_id, next_run_on, is_active
         FROM task_templates WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(db)
    .await?;
    let Some((name, cadence, items, assignee, run_on, active)) = row else {
        return Ok(None);
    };
    if !active {
        return Ok(None);
    }
    let list = items.as_array().cloned().unwrap_or_default();
    let mut written = 0usize;
    for (i, item) in list.iter().enumerate() {
        let (title, priority, due_shift) = match item {
            Value::String(s) => (s.clone(), "normal".to_string(), 0i64),
            Value::Object(o) => (
                o.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Task")
                    .to_string(),
                o.get("priority")
                    .and_then(Value::as_str)
                    .unwrap_or("normal")
                    .to_string(),
                o.get("due_in_days").and_then(Value::as_i64).unwrap_or(0),
            ),
            _ => continue,
        };
        let priority = if ["low", "normal", "high"].contains(&priority.as_str()) {
            priority
        } else {
            "normal".to_string()
        };
        let due = run_on + chrono::Days::new(due_shift.max(0) as u64);
        let new = crate::tasks::models::NewTask {
            title: format!("{title} ({name})"),
            notes: Some(format!("From the recurring template \"{name}\".")),
            due_date: Some(due),
            priority,
            contact_id: None,
            opportunity_id: None,
            assigned_to: assignee,
            created_by: None,
            source: "template".to_string(),
            source_key: Some(format!("template:{id}:{run_on}:{i}")),
            trigger_score: None,
            trigger_category: None,
        };
        if crate::tasks::writer::insert(db, tenant, &new)
            .await?
            .is_some()
        {
            written += 1;
        }
    }
    let next = match cadence.as_str() {
        "daily" => run_on + chrono::Days::new(1),
        "weekly" => run_on + chrono::Days::new(7),
        "monthly" => run_on
            .checked_add_months(chrono::Months::new(1))
            .unwrap_or(run_on + chrono::Days::new(30)),
        _ => run_on + chrono::Days::new(7),
    };
    sqlx::query(
        "UPDATE task_templates SET next_run_on = $3, last_run_at = NOW(),
                                   runs = runs + 1, updated_at = NOW()
         WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .bind(next)
    .execute(db)
    .await?;
    Ok(Some((next, written)))
}

pub async fn run_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    match run_template_row(&state.db, tenant, id).await? {
        None => Err(AppError::NotFound(
            "Template not found, or it is switched off".to_string(),
        )),
        Some((next, written)) => Ok(Json(json!({
            "id": id, "tasks_created": written, "next_run_on": next
        }))),
    }
}

/// The worker's pass: every template whose date has arrived runs once.
pub async fn run_due_templates(db: &sqlx::PgPool) -> usize {
    let due: Vec<(Uuid, Uuid)> = match sqlx::query_as(
        "SELECT id, tenant_id FROM task_templates
         WHERE is_active = true AND next_run_on <= CURRENT_DATE
         ORDER BY next_run_on LIMIT 200",
    )
    .fetch_all(db)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(error = %e, "recurring task templates could not be read");
            return 0;
        }
    };
    let mut ran = 0usize;
    for (id, tenant) in due {
        match run_template_row(db, tenant, id).await {
            Ok(Some(_)) => ran += 1,
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(template = %id, error = %e, "recurring template failed to run")
            }
        }
    }
    ran
}

// ── settings ───────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct UpdateGrowthSettings {
    pub enrichment_enabled: Option<bool>,
    pub city_tags_enabled: Option<bool>,
    pub attribution_enabled: Option<bool>,
    pub city_tag_prefix: Option<String>,
}

pub async fn get_settings(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let s = capture::settings(&state.db, tenant).await?;
    Ok(Json(json!({
        "enrichment_enabled": s.enrichment_enabled,
        "city_tags_enabled": s.city_tags_enabled,
        "attribution_enabled": s.attribution_enabled,
        "city_tag_prefix": s.city_tag_prefix,
    })))
}

pub async fn put_settings(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<UpdateGrowthSettings>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    sqlx::query(
        "INSERT INTO growth_settings
            (tenant_id, enrichment_enabled, city_tags_enabled, attribution_enabled, city_tag_prefix)
         VALUES ($1, COALESCE($2, true), COALESCE($3, true), COALESCE($4, true),
                 COALESCE($5, 'City: '))
         ON CONFLICT (tenant_id) DO UPDATE SET
            enrichment_enabled = COALESCE($2, growth_settings.enrichment_enabled),
            city_tags_enabled = COALESCE($3, growth_settings.city_tags_enabled),
            attribution_enabled = COALESCE($4, growth_settings.attribution_enabled),
            city_tag_prefix = COALESCE($5, growth_settings.city_tag_prefix),
            updated_at = NOW()",
    )
    .bind(tenant)
    .bind(req.enrichment_enabled)
    .bind(req.city_tags_enabled)
    .bind(req.attribution_enabled)
    .bind(req.city_tag_prefix.as_deref())
    .execute(&state.db)
    .await?;
    let s = capture::settings(&state.db, tenant).await?;
    Ok(Json(json!({
        "enrichment_enabled": s.enrichment_enabled,
        "city_tags_enabled": s.city_tags_enabled,
        "attribution_enabled": s.attribution_enabled,
        "city_tag_prefix": s.city_tag_prefix,
    })))
}
