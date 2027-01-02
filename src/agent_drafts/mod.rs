//! Operator agents — the channel-neutral draft store and the ONE approval queue
//! (kanban t_ab92eb5a; design fixed in `docs/operator-agents-2026-12-13.md` §1–§2).
//!
//! THE RULE THIS MODULE EXISTS TO ENFORCE: **an agent never sends.** An agent (n8n, holding its own
//! workspace key) writes a row here. A person presses Approve. Approval is the only path to a
//! transport, and for email/newsletter that path is the one that already exists —
//! [`crate::growth::capture::queue_mail`] → `outbound_messages` → the worker → the provider. There is
//! no second sender, and every other channel (LinkedIn copy, blog, podcast material, ad copy) is
//! approved "copy-out": the draft is marked approved and nothing is posted.
//!
//! Why a new surface instead of widening growth's outreach drafts: `GET /api/growth/outreach`
//! REQUIRES a `contact_id`, so a draft nobody attached to a contact could not be listed at all, and
//! campaign steps only carry email/sms — LinkedIn, blog, podcast and ad copy had nowhere to land.
//! This queue is GLOBAL (no contact required) and names the agent that wrote each row.
//!
//! ONE credential decision, two doors: every route takes a console session OR the workspace's own
//! issued `csk_` key, resolved by [`key_or_session`] — the same shape as `api_v1`, so a
//! `read_only` key is refused every write (by `auth::boundary`, before any handler) and there is no
//! second implementation of "who is calling" to drift.
//!
//! Caps are the deliverable, not a nicety: a generate is refused with a sentence naming the cap
//! (429) when the agent has already written `daily_cap` drafts in the last 24 hours, or when its
//! monthly token ceiling is spent. A silent skip would leave a runner reporting success while
//! producing nothing.

use crate::ai::router as ai_router;
use crate::auth::Claims;
use crate::errors::{ApiResult, AppError};
use crate::growth::capture;
use crate::AppState;
use axum::{
    extract::{Extension, Json, Path, Query, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

/// Every agent slug the store accepts — the same list as the CHECK constraints in migration 298 and
/// the `operator_agents` seed. Named here so a refusal can list the vocabulary instead of saying no.
const AGENT_SLUGS: [&str; 5] = ["content", "outreach", "podcast", "ads", "next_step"];

/// Every channel a draft may carry. `email` and `newsletter` are the two that send (through the one
/// mail path); the rest are copy-out by design.
const CHANNELS: [&str; 6] = ["email", "newsletter", "linkedin", "blog", "podcast", "ads"];

/// How many recipients ONE approval may queue. A newsletter audience is a list, and an unbounded
/// approve would turn one press into an unbounded send. Above this the draft is refused with a
/// sentence telling the operator to split it — never silently truncated.
const MAX_RECIPIENTS: usize = 50;

/// A PLANNING rate for the summary's `est_spend_usd` only. It is not a quoted price and it is not
/// used for billing: the provider's invoice is the truth. The Fleet strip (Mission Control, CEO
/// lane) reads tokens and this estimate side by side.
const PLANNING_USD_PER_MTOKEN: f64 = 1.0;

pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        // LITERAL segments first: axum matches in registration order, so a fixed path registered
        // after a `:param` sibling is swallowed by the param.
        .route("/", get(list_drafts).post(insert_draft))
        .route("/generate", post(generate))
        .route("/summary", get(summary))
        .route("/:id/approve", post(approve))
        .route("/:id/decline", post(decline))
        // Editing the copy while it is still a draft (kanban t_b1f2de71 — the contact next-step box's
        // Edit button, and the same door the queue can use).
        .route("/:id", axum::routing::patch(edit))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            key_or_session,
        ))
}

fn bearer(req: &Request) -> Option<String> {
    req.headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// The tenant comes from the credential — an issued `csk_` key resolves through the metered
/// resolver, a console session through the one session verifier. Both end in the same `Claims`
/// shape, so a handler never asks which door the caller came through.
async fn key_or_session(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let token = bearer(&req).ok_or(AppError::Unauthorized)?;
    let claims = if token.starts_with("csk_") {
        let (tenant, key_id) = crate::external_api::resolve_key(&state, req.headers()).await?;
        let (user_id, role): (Option<Uuid>, String) = sqlx::query_as(
            "SELECT user_id, api_role FROM personal_api_keys WHERE id = $1 AND is_active = true",
        )
        .bind(key_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::Unauthorized)?;
        let now = chrono::Utc::now().timestamp() as usize;
        Claims {
            sub: user_id.unwrap_or(key_id).to_string(),
            aid: tenant.to_string(),
            role,
            wsid: None,
            exp: now + 120,
            iat: now,
            aud: Some("coreswift-api".into()),
            iss: Some("coreswift".into()),
            scope: None,
        }
    } else {
        crate::tenant_context::service(crate::auth::middleware::authenticate_bearer(&state, &token))
            .await?
    };
    let tenant = Uuid::parse_str(&claims.aid).ok();
    req.extensions_mut().insert(claims);
    Ok(crate::tenant_context::scope(tenant, next.run(req)).await)
}

fn tenant_of(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

/// One draft as the queue answers it, with the delivery facts joined in from `outbound_messages`
/// (`delivery_status`, `delivered_at`, `delivery_error`) so the console shows the whole story on one
/// screen instead of asking the mail tables a second question.
#[derive(Debug, sqlx::FromRow)]
pub(crate) struct DraftRow {
    id: Uuid,
    agent: String,
    channel: String,
    title: String,
    subject: Option<String>,
    body: String,
    audience: Value,
    status: String,
    declined_reason: Option<String>,
    approved_at: Option<DateTime<Utc>>,
    sent_message_id: Option<Uuid>,
    tokens_in: i32,
    tokens_out: i32,
    model: Option<String>,
    meta: Value,
    created_at: DateTime<Utc>,
    delivery_status: Option<String>,
    delivered_at: Option<DateTime<Utc>>,
    delivery_error: Option<String>,
}

impl DraftRow {
    pub(crate) fn as_json(&self) -> Value {
        json!({
            "id": self.id,
            "agent": self.agent,
            "channel": self.channel,
            "title": self.title,
            "subject": self.subject,
            "body": self.body,
            "audience": self.audience,
            "status": self.status,
            "declined_reason": self.declined_reason,
            "approved_at": self.approved_at,
            "sent_message_id": self.sent_message_id,
            "tokens_in": self.tokens_in,
            "tokens_out": self.tokens_out,
            "model": self.model,
            "meta": self.meta,
            "created_at": self.created_at,
            "delivery_status": self.delivery_status,
            "delivered_at": self.delivered_at,
            "delivery_error": self.delivery_error,
        })
    }
}

#[derive(Debug, Deserialize)]
pub struct NewDraft {
    pub agent: String,
    pub channel: String,
    pub title: Option<String>,
    pub subject: Option<String>,
    pub body: String,
    pub audience: Option<Value>,
    pub meta: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct GenerateBody {
    pub agent: String,
    pub channel: String,
    /// The caller's own text: what this draft should say, for whom and why. The agent's job
    /// description is NOT passed in here — it is loaded from `operator_agents`, so it lives in one
    /// place and a prompt change does not need a workflow edit.
    pub brief: String,
    pub audience: Option<Value>,
    pub subject: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeclineBody {
    pub reason: Option<String>,
}

/// The agent's definition: the prompt, the schedule and the two caps.
///
/// `pub(crate)` for the contact next-step box (`src/next_step`): it writes its suggestion as a draft
/// through THIS module's caps and THIS module's approval, so it reads the same definition and never
/// a second copy of the limits.
#[derive(Debug, sqlx::FromRow)]
pub(crate) struct AgentDef {
    pub(crate) slug: String,
    pub(crate) display_name: String,
    pub(crate) job_description: String,
    pub(crate) daily_cap: i32,
    pub(crate) monthly_token_cap: i32,
    pub(crate) enabled: bool,
}

fn normalise_agent(raw: &str) -> Result<String, AppError> {
    let slug = raw.trim().to_ascii_lowercase();
    if AGENT_SLUGS.contains(&slug.as_str()) {
        Ok(slug)
    } else {
        Err(AppError::Validation(format!(
            "'{raw}' is not an operator agent — use one of: {}",
            AGENT_SLUGS.join(", ")
        )))
    }
}

fn normalise_channel(raw: &str) -> Result<String, AppError> {
    let ch = raw.trim().to_ascii_lowercase();
    if CHANNELS.contains(&ch.as_str()) {
        Ok(ch)
    } else {
        Err(AppError::Validation(format!(
            "'{raw}' is not a channel a draft can carry — use one of: {}",
            CHANNELS.join(", ")
        )))
    }
}

pub(crate) async fn agent_def(
    db: &sqlx::PgPool,
    tenant: Uuid,
    slug: &str,
) -> Result<AgentDef, AppError> {
    let def: Option<AgentDef> = sqlx::query_as(
        "SELECT slug, display_name, job_description, daily_cap, monthly_token_cap, enabled
         FROM operator_agents WHERE tenant_id = $1 AND slug = $2",
    )
    .bind(tenant)
    .bind(slug)
    .fetch_optional(db)
    .await?;
    def.ok_or_else(|| {
        AppError::Validation(format!(
            "The '{slug}' agent is not configured for this workspace, so nothing was written. \
             An operator adds it under Approvals first."
        ))
    })
}

/// THE CAP GATE. Two dimensions, both answered with a sentence naming the cap — never a silent skip:
/// drafts in the last 24 hours against `daily_cap`, and THIS month's tokens against
/// `monthly_token_cap` (the spend dimension, recorded on every `ai_usage` row tagged `agent:<slug>`).
pub(crate) async fn enforce_caps(
    db: &sqlx::PgPool,
    tenant: Uuid,
    def: &AgentDef,
) -> Result<(), AppError> {
    if !def.enabled {
        return Err(AppError::ServiceUnavailable(format!(
            "The {} is switched off for this account, so nothing was drafted.",
            def.display_name
        )));
    }
    let recent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_drafts
         WHERE tenant_id = $1 AND agent = $2 AND created_at >= now() - interval '24 hours'",
    )
    .bind(tenant)
    .bind(&def.slug)
    .fetch_one(db)
    .await?;
    if recent >= i64::from(def.daily_cap) {
        return Err(AppError::RateLimited(format!(
            "The {} has reached its daily cap of {} drafts in the last 24 hours, so nothing was \
             drafted. It can write again once its oldest draft is more than 24 hours old, or an \
             operator can raise the cap on this workspace's agent record.",
            def.display_name, def.daily_cap
        )));
    }
    let tokens: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(tokens_in + tokens_out), 0) FROM ai_usage
         WHERE tenant_id = $1 AND feature = $2 AND created_at >= date_trunc('month', now())",
    )
    .bind(tenant)
    .bind(format!("agent:{}", def.slug))
    .fetch_one(db)
    .await?;
    if tokens >= i64::from(def.monthly_token_cap) {
        return Err(AppError::RateLimited(format!(
            "The {} has spent its monthly token cap of {} tokens for this month, so nothing was \
             drafted. It writes again when the month turns, or an operator can raise the ceiling on \
             this workspace's agent record.",
            def.display_name, def.monthly_token_cap
        )));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn insert_row(
    db: &sqlx::PgPool,
    tenant: Uuid,
    agent: &str,
    channel: &str,
    title: &str,
    subject: Option<&str>,
    body: &str,
    audience: &Value,
    tokens_in: i32,
    tokens_out: i32,
    model: Option<&str>,
    meta: &Value,
) -> Result<Uuid, AppError> {
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_drafts
            (tenant_id, agent, channel, title, subject, body, audience,
             tokens_in, tokens_out, model, meta)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id",
    )
    .bind(tenant)
    .bind(agent)
    .bind(channel)
    .bind(title)
    .bind(subject)
    .bind(body)
    .bind(audience)
    .bind(tokens_in)
    .bind(tokens_out)
    .bind(model)
    .bind(meta)
    .fetch_one(db)
    .await?;
    Ok(id)
}

/// `POST /api/agent-drafts` — an agent (or a person) writes a draft by hand. Refuses an unknown
/// agent, an unknown channel, an empty body, or a cap breach.
pub async fn insert_draft(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<NewDraft>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let agent = normalise_agent(&req.agent)?;
    let channel = normalise_channel(&req.channel)?;
    let body = req.body.trim().to_string();
    if body.is_empty() {
        return Err(AppError::Validation(
            "A draft needs a body — nothing was written.".into(),
        ));
    }
    let def = agent_def(&state.db, tenant, &agent).await?;
    enforce_caps(&state.db, tenant, &def).await?;
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| derive_title(&body, &agent, &channel));
    let audience = req.audience.unwrap_or_else(|| json!({}));
    let meta = req.meta.unwrap_or_else(|| json!({}));
    let id = insert_row(
        &state.db,
        tenant,
        &agent,
        &channel,
        &title,
        req.subject.as_deref(),
        &body,
        &audience,
        0,
        0,
        None,
        &meta,
    )
    .await?;
    let row = fetch_one(&state, tenant, id).await?;
    Ok((StatusCode::CREATED, Json(json!({"draft": row.as_json()}))))
}

/// `POST /api/agent-drafts/generate` — the agent's own door. Loads the agent's `job_description` as
/// the system prompt, calls THIS workspace's own (BYOK) provider through the one tracked router — so
/// the call is metered in `ai_usage` under `agent:<slug>` — and stores the answer as a draft.
pub async fn generate(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<GenerateBody>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let agent = normalise_agent(&req.agent)?;
    let channel = normalise_channel(&req.channel)?;
    let brief = req.brief.trim().to_string();
    if brief.is_empty() {
        return Err(AppError::Validation(
            "A generate needs a brief — the agent has nothing to write from.".into(),
        ));
    }
    let def = agent_def(&state.db, tenant, &agent).await?;
    enforce_caps(&state.db, tenant, &def).await?;

    let user_prompt = format!(
        "Brief from the operator:\n{brief}\n\nChannel this draft is for: {channel}.\n\
         Write ONE draft for that channel. Start with a line beginning TITLE: and then the copy."
    );
    let answer = ai_router::route_to_llm_tracked_usage(
        &state.db,
        tenant,
        &format!("agent:{agent}"),
        "",
        &def.job_description,
        &user_prompt,
    )
    .await
    .map_err(AppError::ProviderRefused)?;

    let (title, body) = split_title(&answer.text, &agent, &channel);
    let audience = req.audience.unwrap_or_else(|| json!({}));
    let meta = json!({
        "brief": brief,
        "provider": answer.provider,
        "channel": channel,
    });
    let id = insert_row(
        &state.db,
        tenant,
        &agent,
        &channel,
        &title,
        req.subject.as_deref(),
        &body,
        &audience,
        answer.tokens_in,
        answer.tokens_out,
        Some(&answer.model),
        &meta,
    )
    .await?;
    let row = fetch_one(&state, tenant, id).await?;
    Ok((StatusCode::CREATED, Json(json!({"draft": row.as_json()}))))
}

/// `GET /api/agent-drafts?status=draft|all&agent=` — THE GLOBAL QUEUE. No contact id: this is the
/// list an operator opens in the morning, and the one the console's Approvals page reads.
pub async fn list_drafts(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let status = q
        .get("status")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "draft".to_string());
    if status != "all" && !["draft", "approved", "sent", "declined"].contains(&status.as_str()) {
        return Err(AppError::Validation(format!(
            "'{status}' is not a draft status — use draft, approved, sent, declined or all"
        )));
    }
    let agent = match q.get("agent").map(|a| a.trim()).filter(|a| !a.is_empty()) {
        Some(raw) => Some(normalise_agent(raw)?),
        None => None,
    };
    // One literal statement per filter combination — never SQL built with format!.
    let rows: Vec<DraftRow> = match (status.as_str(), agent.as_deref()) {
        ("all", None) => {
            sqlx::query_as(
                "SELECT d.id, d.agent, d.channel, d.title, d.subject, d.body, d.audience,
                        d.status, d.declined_reason, d.approved_at, d.sent_message_id,
                        d.tokens_in, d.tokens_out, d.model, d.meta, d.created_at,
                        o.status AS delivery_status, o.sent_at AS delivered_at,
                        o.error_message AS delivery_error
                 FROM agent_drafts d
                 LEFT JOIN outbound_messages o ON o.id = d.sent_message_id AND o.tenant_id = d.tenant_id
                 WHERE d.tenant_id = $1 ORDER BY d.created_at DESC LIMIT 200",
            )
            .bind(tenant)
            .fetch_all(&state.db)
            .await?
        }
        ("all", Some(a)) => {
            sqlx::query_as(
                "SELECT d.id, d.agent, d.channel, d.title, d.subject, d.body, d.audience,
                        d.status, d.declined_reason, d.approved_at, d.sent_message_id,
                        d.tokens_in, d.tokens_out, d.model, d.meta, d.created_at,
                        o.status AS delivery_status, o.sent_at AS delivered_at,
                        o.error_message AS delivery_error
                 FROM agent_drafts d
                 LEFT JOIN outbound_messages o ON o.id = d.sent_message_id AND o.tenant_id = d.tenant_id
                 WHERE d.tenant_id = $1 AND d.agent = $2 ORDER BY d.created_at DESC LIMIT 200",
            )
            .bind(tenant)
            .bind(a)
            .fetch_all(&state.db)
            .await?
        }
        (_, None) => {
            sqlx::query_as(
                "SELECT d.id, d.agent, d.channel, d.title, d.subject, d.body, d.audience,
                        d.status, d.declined_reason, d.approved_at, d.sent_message_id,
                        d.tokens_in, d.tokens_out, d.model, d.meta, d.created_at,
                        o.status AS delivery_status, o.sent_at AS delivered_at,
                        o.error_message AS delivery_error
                 FROM agent_drafts d
                 LEFT JOIN outbound_messages o ON o.id = d.sent_message_id AND o.tenant_id = d.tenant_id
                 WHERE d.tenant_id = $1 AND d.status = $2 ORDER BY d.created_at DESC LIMIT 200",
            )
            .bind(tenant)
            .bind(&status)
            .fetch_all(&state.db)
            .await?
        }
        (_, Some(a)) => {
            sqlx::query_as(
                "SELECT d.id, d.agent, d.channel, d.title, d.subject, d.body, d.audience,
                        d.status, d.declined_reason, d.approved_at, d.sent_message_id,
                        d.tokens_in, d.tokens_out, d.model, d.meta, d.created_at,
                        o.status AS delivery_status, o.sent_at AS delivered_at,
                        o.error_message AS delivery_error
                 FROM agent_drafts d
                 LEFT JOIN outbound_messages o ON o.id = d.sent_message_id AND o.tenant_id = d.tenant_id
                 WHERE d.tenant_id = $1 AND d.status = $2 AND d.agent = $3
                 ORDER BY d.created_at DESC LIMIT 200",
            )
            .bind(tenant)
            .bind(&status)
            .bind(a)
            .fetch_all(&state.db)
            .await?
        }
    };
    let drafts: Vec<Value> = rows.iter().map(DraftRow::as_json).collect();
    Ok(Json(json!({
        "drafts": drafts,
        "returned": drafts.len(),
        "status": status,
        "agent": agent,
    })))
}

pub(crate) async fn fetch_one(
    state: &AppState,
    tenant: Uuid,
    id: Uuid,
) -> Result<DraftRow, AppError> {
    let row: Option<DraftRow> = sqlx::query_as(
        "SELECT d.id, d.agent, d.channel, d.title, d.subject, d.body, d.audience,
                d.status, d.declined_reason, d.approved_at, d.sent_message_id,
                d.tokens_in, d.tokens_out, d.model, d.meta, d.created_at,
                o.status AS delivery_status, o.sent_at AS delivered_at,
                o.error_message AS delivery_error
         FROM agent_drafts d
         LEFT JOIN outbound_messages o ON o.id = d.sent_message_id AND o.tenant_id = d.tenant_id
         WHERE d.id = $1 AND d.tenant_id = $2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_optional(&state.db)
    .await?;
    row.ok_or_else(|| AppError::NotFound("Draft not found".to_string()))
}

/// Resolve an audience to the addresses ONE approval should queue.
///
/// The audience vocabulary is fixed by the design doc: `{}`, `{contact_id}`, `{list_id}`,
/// `{recipients: [emails]}`. Anything else is refused WITH a sentence, because an approval that
/// silently sends to nobody (or to everybody) is the worst outcome on this surface.
async fn resolve_recipients(
    state: &AppState,
    tenant: Uuid,
    audience: &Value,
) -> Result<Vec<String>, AppError> {
    if let Some(raw) = audience.get("contact_id").and_then(Value::as_str) {
        let contact: Uuid = Uuid::parse_str(raw.trim())
            .map_err(|_| AppError::Validation("audience.contact_id is not an id".into()))?;
        let email: Option<String> =
            sqlx::query_scalar("SELECT email FROM contacts WHERE id = $1 AND tenant_id = $2")
                .bind(contact)
                .bind(tenant)
                .fetch_optional(&state.db)
                .await?
                .flatten();
        let email = email
            .map(|e| e.trim().to_string())
            .filter(|e| e.contains('@'))
            .ok_or_else(|| {
                AppError::Validation(
                    "That contact has no email address, so nothing was sent.".into(),
                )
            })?;
        return Ok(vec![email]);
    }
    if let Some(list) = audience.get("recipients").and_then(Value::as_array) {
        let mut out: Vec<String> = Vec::new();
        for v in list {
            if let Some(e) = v.as_str().map(str::trim).filter(|e| e.contains('@')) {
                out.push(e.to_string());
            }
        }
        if out.is_empty() {
            return Err(AppError::Validation(
                "audience.recipients carries no email address, so nothing was sent.".into(),
            ));
        }
        if out.len() > MAX_RECIPIENTS {
            return Err(AppError::Validation(format!(
                "This draft names {} recipients and one approval may queue at most {MAX_RECIPIENTS} — \
                 split it into smaller drafts, and nothing was sent.",
                out.len()
            )));
        }
        out.dedup();
        return Ok(out);
    }
    if let Some(raw) = audience.get("list_id").and_then(Value::as_str) {
        let list: Uuid = Uuid::parse_str(raw.trim())
            .map_err(|_| AppError::Validation("audience.list_id is not an id".into()))?;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT c.email FROM list_members m
             JOIN contacts c ON c.id = m.contact_id AND c.tenant_id = m.tenant_id
             WHERE m.list_id = $1 AND m.tenant_id = $2 AND c.email IS NOT NULL
               AND position('@' in c.email) > 0
               AND NOT EXISTS (SELECT 1 FROM newsletter_list_opt_outs o
                                WHERE o.tenant_id = m.tenant_id AND o.list_id = m.list_id
                                  AND o.address = lower(btrim(c.email)))
             ORDER BY c.created_at LIMIT $3",
        )
        .bind(list)
        .bind(tenant)
        .bind(MAX_RECIPIENTS as i64 + 1)
        .fetch_all(&state.db)
        .await?;
        if rows.is_empty() {
            return Err(AppError::Validation(
                "That list has no member with an email address, so nothing was sent.".into(),
            ));
        }
        if rows.len() > MAX_RECIPIENTS {
            return Err(AppError::Validation(format!(
                "That list has more than {MAX_RECIPIENTS} reachable members and one approval may queue \
                 at most {MAX_RECIPIENTS} — split it into smaller lists, and nothing was sent."
            )));
        }
        return Ok(rows);
    }
    Err(AppError::Validation(
        "This draft has no audience, so there is nobody to send it to — add a contact, a list or at \
         least one recipient address and approve it again. Nothing was sent.".into(),
    ))
}

/// THE ONE SEND DOOR, callable in-process. `POST /api/agent-drafts/:id/approve` (the approval queue)
/// and the contact next-step box (`POST /api/next-steps/:id/approve`) both end HERE, so there is
/// exactly one place that decides what an approval means, one sender, and no second implementation
/// to drift.
///
/// Email and newsletter queue through the one existing mail path and the row becomes `sent` with its
/// `outbound_messages` id; every other channel becomes `approved` (copy-out) and the answer says so
/// in words, so nobody is left believing a LinkedIn post went out.
pub async fn approve_draft(
    state: &AppState,
    tenant: Uuid,
    id: Uuid,
    approver_sub: Option<Uuid>,
) -> Result<Value, AppError> {
    let row = fetch_one(state, tenant, id).await?;
    if row.status != "draft" {
        return Err(AppError::Conflict(format!(
            "This draft is already {}; only a draft can be approved.",
            row.status
        )));
    }
    // A key has no user row; `approved_by` is a person when a person pressed it.
    let approver: Option<Uuid> = approver_sub;
    let approver = match approver {
        Some(candidate) => {
            sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE id = $1 AND tenant_id = $2")
                .bind(candidate)
                .bind(tenant)
                .fetch_optional(&state.db)
                .await?
        }
        None => None,
    };

    if row.channel == "email" || row.channel == "newsletter" {
        let recipients = resolve_recipients(&state, tenant, &row.audience).await?;
        let subject = row.subject.clone().unwrap_or_else(|| row.title.clone());
        let mut message_ids: Vec<Uuid> = Vec::new();
        for to in &recipients {
            let msg = capture::queue_mail(&state.db, tenant, to, &subject, &row.body).await?;
            message_ids.push(msg);
        }
        let first = message_ids.first().copied();
        sqlx::query(
            "UPDATE agent_drafts
                SET status = 'sent', approved_by = $1, approved_at = NOW(),
                    sent_message_id = $2,
                    meta = meta || jsonb_build_object('sent_message_ids', $3::jsonb),
                    updated_at = NOW()
              WHERE id = $4 AND tenant_id = $5 AND status = 'draft'",
        )
        .bind(approver)
        .bind(first)
        .bind(json!(message_ids))
        .bind(id)
        .bind(tenant)
        .execute(&state.db)
        .await?;
        let after = fetch_one(&state, tenant, id).await?;
        let sentence = if recipients.len() == 1 {
            format!(
                "Approved and queued to {} — the message is in your outbound queue and its delivery \
                 status shows on this page.",
                recipients[0]
            )
        } else {
            format!(
                "Approved and queued to {} recipients — every message is in your outbound queue and \
                 delivery shows on this page.",
                recipients.len()
            )
        };
        return Ok(json!({
            "id": id,
            "status": "sent",
            "channel": row.channel,
            "recipients": recipients.len(),
            "message_id": first,
            "message_ids": message_ids,
            "sentence": sentence,
            "draft": after.as_json(),
        }));
    }

    sqlx::query(
        "UPDATE agent_drafts
            SET status = 'approved', approved_by = $1, approved_at = NOW(), updated_at = NOW()
          WHERE id = $2 AND tenant_id = $3 AND status = 'draft'",
    )
    .bind(approver)
    .bind(id)
    .bind(tenant)
    .execute(&state.db)
    .await?;
    let after = fetch_one(state, tenant, id).await?;
    Ok(json!({
        "id": id,
        "status": "approved",
        "channel": row.channel,
        "sentence": format!(
            "Approved as copy-out: {} has no transport in this app, so nothing was sent — the copy is \
             ready to take where it belongs.",
            row.channel
        ),
        "draft": after.as_json(),
    }))
}

/// `POST /api/agent-drafts/:id/approve` — the queue's arm of THE ONE SEND DOOR.
pub async fn approve(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let approver = Uuid::parse_str(&claims.sub).ok();
    Ok(Json(approve_draft(&state, tenant, id, approver).await?))
}

/// Decline ONE draft with a reason kept — the other half of the decision. Called by the queue's own
/// arm and by the contact next-step box (Dismiss), so a dismissal and a decline are one record.
pub async fn decline_draft(
    state: &AppState,
    tenant: Uuid,
    id: Uuid,
    reason: Option<&str>,
) -> Result<Value, AppError> {
    let reason = reason
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty());
    let r = sqlx::query(
        "UPDATE agent_drafts
            SET status = 'declined', declined_reason = $1, updated_at = NOW()
          WHERE id = $2 AND tenant_id = $3 AND status = 'draft'",
    )
    .bind(reason.as_deref())
    .bind(id)
    .bind(tenant)
    .execute(&state.db)
    .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "Draft not found (or it is no longer a draft)".to_string(),
        ));
    }
    let after = fetch_one(state, tenant, id).await?;
    Ok(json!({
        "id": id,
        "status": "declined",
        "reason": reason,
        "draft": after.as_json(),
    }))
}

/// `POST /api/agent-drafts/:id/decline` — the queue's arm of the decline.
pub async fn decline(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    body: Option<Json<DeclineBody>>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let reason = body.and_then(|Json(b)| b.reason);
    Ok(Json(
        decline_draft(&state, tenant, id, reason.as_deref()).await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct EditDraftBody {
    pub subject: Option<String>,
    pub body: Option<String>,
}

/// Edit the COPY of ONE draft while it is still unapproved. A row that has been approved or declined
/// is closed: what was approved is what was sent, so it cannot be rewritten afterwards. Returns the
/// draft as the queue paints it.
pub async fn update_draft(
    state: &AppState,
    tenant: Uuid,
    id: Uuid,
    subject: Option<&str>,
    body: Option<&str>,
) -> Result<Value, AppError> {
    let row = fetch_one(state, tenant, id).await?;
    if row.status != "draft" {
        return Err(AppError::Conflict(format!(
            "This draft is already {}; only a draft that has not been approved can be edited.",
            row.status
        )));
    }
    let new_body = body.map(|b| b.trim().to_string());
    if let Some(b) = &new_body {
        if b.is_empty() {
            return Err(AppError::Validation(
                "A draft needs a body — the edit was not saved.".into(),
            ));
        }
    }
    let new_subject = subject.map(|s| s.trim().to_string());
    sqlx::query(
        "UPDATE agent_drafts
            SET subject = COALESCE($1, subject), body = COALESCE($2, body), updated_at = NOW()
          WHERE id = $3 AND tenant_id = $4 AND status = 'draft'",
    )
    .bind(new_subject.as_deref())
    .bind(new_body.as_deref())
    .bind(id)
    .bind(tenant)
    .execute(&state.db)
    .await?;
    let after = fetch_one(state, tenant, id).await?;
    Ok(json!({"id": id, "status": after.status, "draft": after.as_json()}))
}

/// `PATCH /api/agent-drafts/:id` — edit the subject or the body of a draft nobody has approved yet.
pub async fn edit(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<EditDraftBody>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let out = update_draft(
        &state,
        tenant,
        id,
        req.subject.as_deref(),
        req.body.as_deref(),
    )
    .await?;
    Ok(Json(out))
}

#[derive(Debug, sqlx::FromRow)]
struct AgentTally {
    slug: String,
    display_name: String,
    daily_cap: i32,
    monthly_token_cap: i32,
    enabled: bool,
    drafts_24h: i64,
    approved_today: i64,
    sent_today: i64,
    declined_today: i64,
    waiting: i64,
}

/// `GET /api/agent-drafts/summary` — per agent: what it wrote, what was approved, sent and declined,
/// what is waiting, its tokens today, its ceiling, and an estimated spend. The caps are read from the
/// SAME rows `generate` enforces, so the number a runner reads before generating is the number that
/// will refuse it. Answers 200 with zero drafts.
pub async fn summary(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant = tenant_of(&claims)?;
    let tallies: Vec<AgentTally> = sqlx::query_as(
        "SELECT a.slug, a.display_name, a.daily_cap, a.monthly_token_cap, a.enabled,
                count(d.id) FILTER (WHERE d.created_at >= now() - interval '24 hours') AS drafts_24h,
                count(d.id) FILTER (WHERE d.status = 'approved'
                                      AND d.created_at >= date_trunc('day', now()))
                    AS approved_today,
                count(d.id) FILTER (WHERE d.status = 'sent'
                                      AND d.created_at >= date_trunc('day', now()))
                    AS sent_today,
                count(d.id) FILTER (WHERE d.status = 'declined'
                                      AND d.created_at >= date_trunc('day', now()))
                    AS declined_today,
                count(d.id) FILTER (WHERE d.status = 'draft') AS waiting
         FROM operator_agents a
         LEFT JOIN agent_drafts d ON d.tenant_id = a.tenant_id AND d.agent = a.slug
         WHERE a.tenant_id = $1
         GROUP BY a.slug, a.display_name, a.daily_cap, a.monthly_token_cap, a.enabled
         ORDER BY a.slug",
    )
    .bind(tenant)
    .fetch_all(&state.db)
    .await?;

    let usage: Vec<(String, i64)> = sqlx::query_as(
        "SELECT feature, COALESCE(sum(tokens_in + tokens_out), 0)::bigint
         FROM ai_usage
         WHERE tenant_id = $1 AND feature LIKE 'agent:%'
           AND created_at >= date_trunc('day', now())
         GROUP BY feature",
    )
    .bind(tenant)
    .fetch_all(&state.db)
    .await?;
    let tokens_today = |slug: &str| -> i64 {
        let key = format!("agent:{slug}");
        usage
            .iter()
            .find(|(f, _)| *f == key)
            .map(|(_, n)| *n)
            .unwrap_or(0)
    };

    let agents: Vec<Value> = tallies
        .iter()
        .map(|t| {
            let tokens = tokens_today(&t.slug);
            json!({
                "agent": t.slug,
                "display_name": t.display_name,
                "enabled": t.enabled,
                "drafts_24h": t.drafts_24h,
                "daily_cap": t.daily_cap,
                "approved_today": t.approved_today,
                "sent_today": t.sent_today,
                "declined_today": t.declined_today,
                "waiting": t.waiting,
                "tokens_today": tokens,
                "monthly_token_cap": t.monthly_token_cap,
                "est_spend_usd": ((tokens as f64 / 1_000_000.0) * PLANNING_USD_PER_MTOKEN
                    * 100.0).round() / 100.0,
            })
        })
        .collect();
    Ok(Json(json!({"agents": agents, "returned": agents.len()})))
}

/// A title from a body: the agent is asked for a `TITLE:` first line; a body without one gets its
/// own first sentence, and never an empty string (the column is NOT NULL and a nameless row is
/// unfindable in the queue).
fn derive_title(body: &str, agent: &str, channel: &str) -> String {
    let first = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let cut: String = first.chars().take(90).collect();
    if cut.is_empty() {
        format!("{agent} draft ({channel})")
    } else {
        cut
    }
}

/// Split an answer into (title, body). The prompt asks for `TITLE: …` first; when the model omits it
/// the whole answer is the body and the title falls back to the brief's first line.
fn split_title(answer: &str, agent: &str, channel: &str) -> (String, String) {
    let trimmed = answer.trim();
    let mut lines = trimmed.lines();
    if let Some(first) = lines.next() {
        let line = first.trim();
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("title:").map(|_| line[6..].trim()) {
            if !rest.is_empty() {
                let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
                return (
                    rest.chars().take(200).collect(),
                    if body.is_empty() {
                        trimmed.to_string()
                    } else {
                        body
                    },
                );
            }
        }
    }
    (derive_title(trimmed, agent, channel), trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_line_is_lifted_out_of_the_body() {
        let (t, b) = split_title(
            "TITLE: The quiet inbox\n\nHello there.",
            "content",
            "newsletter",
        );
        assert_eq!(t, "The quiet inbox");
        assert_eq!(b, "Hello there.");
    }

    #[test]
    fn an_answer_without_a_title_still_gets_one() {
        let (t, b) = split_title("Hello there. Second line.", "outreach", "email");
        assert_eq!(t, "Hello there. Second line.");
        assert_eq!(b, "Hello there. Second line.");
    }

    #[test]
    fn the_agent_and_channel_vocabularies_are_closed() {
        assert!(normalise_agent("CONTENT").is_ok());
        assert!(normalise_agent("seo").is_err());
        assert!(normalise_channel("LinkedIn").is_ok());
        assert!(normalise_channel("sms").is_err());
    }
}
