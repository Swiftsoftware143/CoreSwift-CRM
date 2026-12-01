use crate::ai::engine;
use crate::ai::models::*;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Json, State},
    response::IntoResponse,
};
use serde_json::json;
use uuid::Uuid;

/// POST /api/ai/prioritize — Score and rank all contacts by priority
pub async fn prioritize(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<PrioritizeRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    // Pull contacts joined with health scores, last activity, and risk level
    let contacts = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            Option<String>, // c.email — NULLABLE in `contacts` (t_b25a9002)
            i32,
            Option<i32>,
            Option<String>,
            Option<chrono::DateTime<chrono::Utc>>,
        ),
    >(
        // `contacts` has no `name` column (first_name/last_name) — selecting `c.name` made this
        // endpoint answer 500 Database error the first time it was ever called (kanban t_4b6f1a5c;
        // the log says "column c.name does not exist"). Same CONCAT idiom as compose_message.
        // The two LEFT JOINs are also pinned to the tenant: they matched on the entity id alone.
        r#"SELECT c.id, CONCAT(c.first_name, ' ', c.last_name) AS name, c.email,
                  COALESCE(cs.total_score, 0) as score,
                  ah.score as health_score,
                  ah.risk_level,
                  ah.last_active_at
           FROM contacts c
           LEFT JOIN scores cs ON cs.contact_id = c.id AND cs.tenant_id = $1
           LEFT JOIN account_health ah ON ah.entity_id = c.id AND ah.entity_type = 'contact' AND ah.tenant_id = $1
           WHERE c.tenant_id = $1
           ORDER BY ah.score ASC NULLS LAST, cs.total_score DESC NULLS LAST
           LIMIT $2"#,
    )
    .bind(tid)
    .bind(r.limit.unwrap_or(50))
    .fetch_all(&s.db)
    .await?;

    let mut prioritized: Vec<serde_json::Value> = contacts
        .into_iter()
        .map(|(id, name, email, score, health, risk, last)| {
            let health_score = health.unwrap_or(100);
            let days_inactive = last
                .map(|t| (chrono::Utc::now() - t).num_days() as i32)
                .unwrap_or(0);
            let risk_level = risk.unwrap_or_else(|| "healthy".to_string());
            let priority = (score as f64 * 0.4)
                + ((100 - health_score) as f64 * 0.3)
                + (days_inactive as f64 * 0.2);

            let action = if risk_level == "critical" {
                "human_callback"
            } else if risk_level == "at_risk" {
                "re_engage_email"
            } else if days_inactive > 0 {
                "checklist_stage"
            } else {
                "monitor"
            };

            json!({
                "contact_id": id,
                "name": name,
                "email": email,
                "score": score,
                "health_score": health_score,
                "risk_level": risk_level,
                "days_inactive": days_inactive,
                "priority_score": (priority * 100.0).round() / 100.0,
                "recommended_action": action,
            })
        })
        .collect();

    // Sort by priority descending
    prioritized.sort_by(|a, b| {
        let pa = a["priority_score"].as_f64().unwrap_or(0.0);
        let pb = b["priority_score"].as_f64().unwrap_or(0.0);
        pb.partial_cmp(&pa).unwrap_or(std::cmp::Ordering::Equal)
    });

    Ok(Json(
        json!({"prioritized": prioritized, "count": prioritized.len()}),
    ))
}

/// POST /api/ai/predict — Predict win probability for a specific contact
pub async fn predict(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<PredictRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    // Gather signals
    let positive = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT COUNT(*) FROM events WHERE tenant_id = $1 AND entity_id = $2
         AND event_type IN ('login', 'feature_used', 'email.opened', 'email.clicked', 'api_call')",
    )
    .bind(tid)
    .bind(r.contact_id)
    .fetch_one(&s.db)
    .await?
    .unwrap_or(0);

    let negative = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT COUNT(*) FROM events WHERE tenant_id = $1 AND entity_id = $2
         AND event_type IN ('failed_action', 'complaint', 'unsubscribe', 'days_inactive')",
    )
    .bind(tid)
    .bind(r.contact_id)
    .fetch_one(&s.db)
    .await?
    .unwrap_or(0);

    let health = sqlx::query_as::<_, (Option<i32>, Option<String>)>(
        "SELECT score, risk_level FROM account_health WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2"
    ).bind(tid).bind(r.contact_id).fetch_optional(&s.db).await?;

    let (score, risk) = health.unwrap_or((Some(50), Some("unknown".to_string())));

    // Simple weighted prediction
    let win_prob = ((positive as f64 * 0.15) + (score.unwrap_or(50) as f64 * 0.01)
        - (negative as f64 * 0.1))
        .clamp(0.0, 1.0);

    let rec = recommendation(win_prob, risk.as_deref());

    Ok(Json(json!({
        "contact_id": r.contact_id,
        "win_probability": win_prob,
        "key_signals": json!({"positive_signals": positive, "negative_signals": negative}),
        "recommendation": rec
    })))
}

/// The recommendation ladder — one scale, read from the BOTTOM of the probability up.
///
/// It was inverted until kanban t_e4e903cf: `win_prob >= 0.7` answered **"paused"**, so the leads most
/// likely to convert were told to stop, and 0.3–0.7 answered "discount", so the middle of the book was
/// asked to cut its price. The confident action now belongs to the best lead and the cautious one to
/// the weakest:
///
/// | win probability | recommendation | what it means |
/// |-----------------|----------------|---------------|
/// | `>= 0.70`       | `close`        | best leads: ask for the decision |
/// | `0.40 .. 0.70`  | `advance`      | keep the next step moving |
/// | `< 0.40`        | `nurture`      | stay in touch, ask for nothing |
///
/// `escalate` is an OVERRIDE, not a rung on the ladder: a contact in critical account health is handed
/// to a human instead of being worked automatically. It applies only BELOW the top band, so the ladder
/// stays monotone where a person reads it — a red-health lead at 0.9 win probability still gets the
/// confident action, because "the best lead is a pause" is the exact defect this function replaces.
fn recommendation(win_prob: f64, risk: Option<&str>) -> &'static str {
    if risk == Some("critical") && win_prob < 0.70 {
        return "escalate";
    }
    if win_prob >= 0.70 {
        "close"
    } else if win_prob >= 0.40 {
        "advance"
    } else {
        "nurture"
    }
}

#[cfg(test)]
mod ladder_tests {
    use super::recommendation;

    /// The 0.69 / 0.70 / 0.71 boundaries, named in kanban t_e4e903cf: the best leads must never be
    /// told to pause, and the top of the middle band must not read as the top of the ladder.
    #[test]
    fn the_ladder_is_never_inverted_at_the_top_boundary() {
        assert_eq!(recommendation(0.69, Some("unknown")), "advance");
        assert_eq!(recommendation(0.70, Some("unknown")), "close");
        assert_eq!(recommendation(0.71, Some("unknown")), "close");
        // A lead that is better than another can never get the more cautious action.
        assert_ne!(recommendation(0.71, Some("unknown")), "paused");
        assert_ne!(recommendation(0.71, Some("unknown")), "nurture");
    }

    #[test]
    fn the_ladder_is_monotone_across_its_whole_range() {
        let rungs = ["nurture", "advance", "close"];
        let rank = |p: f64| {
            rungs
                .iter()
                .position(|r| *r == recommendation(p, Some("unknown")))
                .expect("every probability answers a rung on the ladder")
        };
        let mut previous = 0usize;
        for step in 0..=100 {
            let current = rank(step as f64 / 100.0);
            assert!(
                current >= previous,
                "the ladder went backwards at {:.2}: a better lead got the more cautious action",
                step as f64 / 100.0
            );
            previous = current;
        }
        assert_eq!(recommendation(0.0, Some("unknown")), "nurture");
        assert_eq!(recommendation(1.0, Some("unknown")), "close");
    }

    #[test]
    fn the_lower_boundary_of_the_middle_band_is_exact() {
        assert_eq!(recommendation(0.39, Some("unknown")), "nurture");
        assert_eq!(recommendation(0.40, Some("unknown")), "advance");
    }

    #[test]
    fn critical_health_escalates_below_the_top_band_only() {
        assert_eq!(recommendation(0.2, Some("critical")), "escalate");
        assert_eq!(recommendation(0.69, Some("critical")), "escalate");
        assert_eq!(recommendation(0.70, Some("critical")), "close");
        assert_eq!(recommendation(0.9, Some("critical")), "close");
    }
}

/// POST /api/ai/recommend — Get segmentation and campaign recommendations
pub async fn recommend(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<CampaignRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let rec = engine::recommend_campaign(&s.db, tid, &r.campaign_goal).await;
    Ok(Json(json!(rec)))
}

/// POST /api/ai/message — AI-compose a follow-up message for a specific context
pub async fn compose_message(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<ComposeMessageRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    match compose_for_contact(
        &s.db,
        tid,
        r.contact_id,
        &r.context,
        &r.channel,
        r.tone.as_deref(),
    )
    .await
    {
        Ok(v) => Ok(Json(v)),
        Err(ComposeError::NotFound) => Err(AppError::NotFound("Contact not found".to_string())),
        Err(ComposeError::Db(e)) => Err(AppError::Database(e)),
    }
}

/// Why a compose request could not be served — the HTTP route maps this onto `AppError`,
/// the `ai.compose` webhook action (src/webhook/actions.rs) onto its own string form.
pub enum ComposeError {
    NotFound,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ComposeError {
    fn from(e: sqlx::Error) -> Self {
        ComposeError::Db(e)
    }
}

impl std::fmt::Display for ComposeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ComposeError::NotFound => write!(f, "Contact not found"),
            ComposeError::Db(e) => write!(f, "DB error: {e}"),
        }
    }
}

/// Shared AI-compose implementation: `POST /api/ai/message` and the `ai.compose`
/// webhook action both call this, so an integrator gets exactly what the app's own
/// composer returns (t_e041e281 — the action was allow-listed for every tenant while
/// `route_action()` had no arm for it).
pub async fn compose_for_contact(
    db: &sqlx::PgPool,
    tid: Uuid,
    contact_id: Uuid,
    context: &str,
    channel: &str,
    tone: Option<&str>,
) -> Result<serde_json::Value, ComposeError> {
    // Get contact info for personalization
    // `contacts.email` is NULLABLE with no default: NULL is real data (a contact without an address),
    // so it decodes as `Option<String>` and reaches the composer as an absent value instead of failing
    // the whole call (t_b25a9002; measured 500 "column 1: unexpected null" on the pre-fix binary).
    let contact = sqlx::query_as::<_, (String, Option<String>, Option<String>)>(
        "SELECT CONCAT(first_name, ' ', last_name) AS name, email, phone FROM contacts WHERE id = $1 AND tenant_id = $2"
    ).bind(contact_id).bind(tid).fetch_optional(db).await?
    .ok_or(ComposeError::NotFound)?;

    let (name, _email, _phone) = contact;

    // Get health context
    let assessment = engine::assess_churn_risk(db, tid, contact_id).await;
    let template_slug = engine::select_template(context, assessment.churn_probability);

    // Try AI-powered composition via DeepSeek (with OpenAI/Anthropic fallback)
    // ONE resolver: the sealed per-account store the console writes, never a second field.
    let mk = crate::provider_keys::model_keys_with_source(db, tid).await;

    let body = if !mk.keys.is_empty() {
        crate::ai::router::ai_compose_follow_up(
            db,
            tid,
            &mk,
            &name,
            &name, // business_name same as contact name for now
            context,
            (assessment.churn_probability * 100.0) as i32,
            assessment.signals_count,
        )
        .await
    } else {
        compose_body(context, &name, tone.unwrap_or("friendly"), &assessment)
    };

    let subject = compose_subject(context, &name, &assessment);

    let msg_id = Uuid::new_v4();

    // Save the composed message as a template
    let _ = sqlx::query(
        r#"INSERT INTO message_templates (id, tenant_id, name, channel, subject, body, variables)
           VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
    )
    .bind(msg_id)
    .bind(tid)
    .bind(format!("ai_composed_{}_{}", context, contact_id))
    .bind(channel)
    .bind(&subject)
    .bind(&body)
    .bind(json!({"ai_generated": true, "context": context, "template": template_slug}))
    .execute(db)
    .await;

    Ok(json!({
        "subject": subject,
        "body": body,
        "message_id": msg_id,
        "template_slug": template_slug,
        "churn_probability": assessment.churn_probability
    }))
}

/// POST /api/ai/channel — AI-suggest the best channel for follow-up
pub async fn suggest_channel(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<ChannelRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let suggestion = engine::suggest_channel(&s.db, tid, r.contact_id, &r.context).await;
    Ok(Json(json!(suggestion)))
}

/// POST /api/ai/timing — AI-suggest optimal send time
pub async fn suggest_timing(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<TimingRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let suggestion = engine::suggest_timing(&s.db, tid, r.contact_id).await;
    Ok(Json(json!(suggestion)))
}

/// POST /api/ai/risk — Assess churn risk for a single contact
pub async fn assess_churn_risk(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<ChurnRequest>,
) -> ApiResult<impl IntoResponse> {
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let assessment = engine::assess_churn_risk(&s.db, tid, r.contact_id).await;
    Ok(Json(json!(assessment)))
}

fn compose_body(context: &str, name: &str, tone: &str, assessment: &ChurnAssessment) -> String {
    match (context, tone) {
        ("abandoned_signup", "urgent") => format!(
            "Hi {name},\n\nYour directory profile is almost complete! Don't let your listing go live without the final details — prospects are searching for businesses like yours right now.\n\nComplete your profile in 2 minutes: {{checklist_link}}\n\nBest,\nThe CRM Swift Team"
        ),
        ("abandoned_signup", _) => format!(
            "Hi {name},\n\nThanks for starting your directory profile! Just a few quick details to finish setting up your listing:\n- Add your business hours\n- Upload your logo\n- Choose your keywords\n\nIt takes 2 minutes: {{checklist_link}}\n\nBest,\nThe CRM Swift Team"
        ),
        ("inactive_trial", "urgent") => format!(
            "Hi {name},\n\nYour trial is expiring soon and we noticed you haven't had a chance to explore the platform yet. I'd love to schedule a 10-minute walkthrough to show you how businesses like yours are getting results.\n\nBook a call: {{booking_link}}\n\nBest,\nThe CRM Swift Team"
        ),
        ("inactive_trial", _) => format!(
            "Hi {name},\n\nJust checking in! Your CRM Swift trial is active and we want to make sure you're getting the most out of it. Here are a few things you can try:\n- Import your contacts\n- Set up your first pipeline\n- Create an automation rule\n\nNeed help? Just reply to this email.\n\nBest,\nThe CRM Swift Team"
        ),
        ("checklist_stage_2", _) => format!(
            "Hi {name},\n\nGreat progress! You've completed the first onboarding step. Next up:\n- Add your business hours to your profile\n\nThis helps prospects know when to reach you: {{checklist_link}}\n\nBest,\nThe CRM Swift Team"
        ),
        ("checklist_stage_3", _) => format!(
            "Hi {name},\n\nAlmost there! The last step is adding your keywords so prospects can find you in search results.\n\nAdd your keywords: {{checklist_link}}\n\nBest,\nThe CRM Swift Team"
        ),
        ("churn_risk", _) if assessment.churn_probability >= 0.7 => format!(
            "Hi {name},\n\nWe noticed you haven't been active recently and we want to make sure everything is working for you. As a valued CRM Swift user, I'd like to offer a personal check-in call to help you get the most out of the platform.\n\nSchedule a 15-minute call: {{booking_link}}\n\nYour account health score is {} — let's get that back up.\n\nBest,\nThe CRM Swift Team",
            (assessment.churn_probability * 100.0) as i32
        ),
        ("churn_risk", _) => format!(
            "Hi {name},\n\nJust wanted to check in! We noticed it's been a little while since you last logged in. Is there anything we can help with?\n\nReply to this email and a real person will get back to you.\n\nBest,\nThe CRM Swift Team"
        ),
        ("renewal", _) => format!(
            "Hi {name},\n\nYour CRM Swift subscription is up for renewal soon. To keep enjoying uninterrupted access to all features, simply click below to renew:\n\nRenew now: {{checkout_url}}\n\nThanks for being a valued customer!\nThe CRM Swift Team"
        ),
        _ => format!(
            "Hi {name},\n\nJust a quick update from CRM Swift. We're here to help you grow your business.\n\nBest,\nThe CRM Swift Team"
        ),
    }
}

fn compose_subject(context: &str, name: &str, assessment: &ChurnAssessment) -> String {
    match context {
        "abandoned_signup" => format!("{name}, finish setting up your profile"),
        "inactive_trial" if assessment.churn_probability >= 0.5 => {
            format!("{name}, your trial needs attention")
        }
        "inactive_trial" => format!("{name}, want a hand getting started?"),
        "checklist_stage_2" => "Next step: Add your business hours".to_string(),
        "checklist_stage_3" => "Final step: Add your keywords".to_string(),
        "churn_risk" if assessment.churn_probability >= 0.7 => format!("{name}, can we help?"),
        "churn_risk" => format!("{name}, checking in"),
        "renewal" => "Your CRM Swift renewal is coming up".to_string(),
        _ => "Update from CRM Swift".to_string(),
    }
}

/// The ONE plain-English sentence every AI surface answers when the account has no provider key.
///
/// Shared with `POST /private-email/messages/:id/summarize` (kanban t_13b99a22) so the two buttons
/// describe the same state in the same words instead of drifting into two different explanations.
pub const NO_AI_KEY_SENTENCE: &str =
    "AI features need an AI provider key on this account. Add one in Settings, then this will work.";

/// The system prompt for a factual question about the account's own mail.
const ASSISTANT_SYSTEM: &str = "You answer questions about a business's own email for the person \
who owns that inbox. Use ONLY the messages supplied below. Never use outside knowledge about a \
sender, a company, a product or anyone named. If the answer is not in the supplied messages, say \
plainly that it is not in the messages and stop there — do not guess and do not offer a likely \
answer. Never invent a name, a number, a date, an amount, a deadline or a promise. When the \
messages do contain the answer, give it and name the message it came from. Answer in at most six \
short sentences of plain English.";

/// The system prompt for "Draft a reply" — the answer is placed in the composer, NEVER sent.
const ASSISTANT_DRAFT_SYSTEM: &str = "You write the body of a reply to ONE email, on behalf of the \
business that received it. Use ONLY the facts in that email — never invent a name, a number, a \
date, an amount, a deadline or a promise, and never commit the business to anything the email does \
not already state. If the sender asked something the email does not answer, the reply says a person \
will check and come back, instead of guessing. Write the reply body only: no subject line, no \
\"Subject:\" prefix, no signature block, no markdown, plain English, at most 150 words.";

/// `POST /api/ai/assistant` — ask a question about this account's OWN mail.
///
/// Two rules, both from David's standing AI rule (B205) and the private-email parity card
/// (t_13b99a22):
///   * the model is given STORED ROWS and nothing else — a message by id (subject / sender /
///     body cut to the same 6000 characters the summarise button uses), or the ten newest inbox
///     messages plus the folder counts the sidebar shows. A caller cannot inject context;
///   * the answer is TEXT. Nothing here sends mail: the only senders are the private-email routes,
///     so "Draft a reply" can fill a composer and can never deliver.
///
/// The call goes through `route_to_llm_tracked`, so the spend appears on `GET /api/ai/usage` as the
/// `email_assistant` feature rather than vanishing.
pub async fn assistant(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<AssistantRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    use sqlx::Row;
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let question = r.question.trim().to_string();
    if question.is_empty() {
        return Err(AppError::Validation("Type a question first.".into()));
    }
    let mode = r.mode.as_deref().unwrap_or("answer").trim().to_string();
    if mode != "answer" && mode != "draft_reply" {
        return Err(AppError::Validation(
            "The assistant can answer a question or draft a reply — nothing else.".into(),
        ));
    }
    if mode == "draft_reply" && r.message_id.is_none() {
        return Err(AppError::Validation(
            "Pick a message first, then the assistant can draft a reply to it.".into(),
        ));
    }

    // NO KEY, NO PRETENDED ANSWER. Refused before any provider is touched, so an account without a
    // key produces zero provider calls and zero `ai_usage` rows.
    let mk = crate::provider_keys::model_keys_with_source(&s.db, tid).await;
    if mk.keys.is_empty() {
        return Err(AppError::ServiceUnavailable(NO_AI_KEY_SENTENCE.into()));
    }

    // ── CONTEXT: stored rows, tenant-scoped, built here and never supplied by the caller ──
    let mut context = serde_json::Map::new();
    let user_prompt: String;
    match r.message_id {
        Some(mid) => {
            let row = sqlx::query(
                "SELECT subject, from_address, from_name, received_at, body_plain
                   FROM private_email_messages
                  WHERE id = $1 AND tenant_id = $2",
            )
            .bind(mid)
            .bind(tid)
            .fetch_optional(&s.db)
            .await
            .map_err(AppError::Database)?
            // Another account's id looks exactly like a missing one — never "forbidden", which would
            // confirm the row exists somewhere else.
            .ok_or_else(|| AppError::NotFound("Message not found".into()))?;

            let subject: String = row.try_get("subject").unwrap_or_default();
            let from_address: String = row.try_get("from_address").unwrap_or_default();
            let from_name: Option<String> = row.try_get("from_name").ok();
            let body: String = row.try_get("body_plain").unwrap_or_default();
            let received_at: chrono::DateTime<chrono::Utc> = row
                .try_get("received_at")
                .unwrap_or_else(|_| chrono::Utc::now());
            let sender = match from_name.as_deref() {
                Some(n) if !n.trim().is_empty() => format!("{} <{}>", n.trim(), from_address),
                _ => from_address.clone(),
            };

            // Same cut as the summarise button: the question is about the message's meaning, not
            // about posting a book to a model.
            let cut: String = body.chars().take(6000).collect();
            let truncated = body.chars().count() > cut.chars().count();
            context.insert("kind".into(), json!("message"));
            context.insert("message_id".into(), json!(mid));
            context.insert("subject".into(), json!(subject));
            context.insert("from".into(), json!(sender));
            context.insert("received_at".into(), json!(received_at.to_rfc3339()));
            context.insert("body_truncated".into(), json!(truncated));

            user_prompt = if mode == "draft_reply" {
                format!(
                    "The email to reply to:\nFrom: {}\nReceived: {}\nSubject: {}\n\n{}\n\n\
                     What the owner asked for: {}",
                    sender,
                    received_at.to_rfc3339(),
                    subject,
                    cut,
                    question
                )
            } else {
                format!(
                    "The owner's question: {}\n\nMessage:\nFrom: {}\nReceived: {}\nSubject: {}\n\n{}",
                    question,
                    sender,
                    received_at.to_rfc3339(),
                    subject,
                    cut
                )
            };
        }
        None => {
            let rows = sqlx::query(
                "SELECT subject, from_address, from_name, received_at
                   FROM private_email_messages
                  WHERE tenant_id = $1 AND (folder = 'inbox' OR folder LIKE 'inbox/%')
                  ORDER BY received_at DESC
                  LIMIT 10",
            )
            .bind(tid)
            .fetch_all(&s.db)
            .await
            .map_err(AppError::Database)?;

            let counts = crate::private_email::messages_handler::folder_counts(&s.db, tid)
                .await
                .map_err(AppError::Database)?;

            let mut listed = String::new();
            for row in &rows {
                let subject: String = row.try_get("subject").unwrap_or_default();
                let from_address: String = row.try_get("from_address").unwrap_or_default();
                let from_name: Option<String> = row.try_get("from_name").ok();
                let received_at: chrono::DateTime<chrono::Utc> = row
                    .try_get("received_at")
                    .unwrap_or_else(|_| chrono::Utc::now());
                listed.push_str(&format!(
                    "- {} — {} — {}\n",
                    received_at.format("%Y-%m-%d %H:%M"),
                    if subject.trim().is_empty() {
                        "(no subject)"
                    } else {
                        subject.trim()
                    },
                    match from_name.as_deref() {
                        Some(n) if !n.trim().is_empty() => n.trim().to_string(),
                        _ => from_address,
                    }
                ));
            }
            // A model handed an empty list will answer anyway; say so instead of letting it fill the
            // silence with a plausible-sounding inbox.
            let listed = if listed.trim().is_empty() {
                "(there are no messages in the inbox)".to_string()
            } else {
                listed
            };

            context.insert("kind".into(), json!("inbox"));
            context.insert("messages_read".into(), json!(rows.len()));
            context.insert("folders".into(), json!(counts.summary_sentence()));

            user_prompt = format!(
                "The owner's question: {}\n\nFolder counts right now: {}\n\n\
                 The ten newest inbox messages (sender, subject, arrival — bodies are not supplied \
                 in this answer mode; open a message and ask about it for its text):\n{}",
                question,
                counts.summary_sentence(),
                listed
            );
        }
    }

    let system = if mode == "draft_reply" {
        ASSISTANT_DRAFT_SYSTEM
    } else {
        ASSISTANT_SYSTEM
    };

    match crate::ai::router::route_to_llm_tracked(
        &s.db,
        tid,
        "email_assistant",
        "deepseek",
        &mk,
        system,
        &user_prompt,
    )
    .await
    {
        Ok(answer) => Ok(Json(json!({
            "answer": answer,
            "mode": mode,
            "message_id": r.message_id,
            "context": context,
            // A draft is text for a composer. Stated in the payload so no client can read this
            // response as "sent".
            "sent": false,
        }))),
        Err(e) => Err(AppError::ServiceUnavailable(format!(
            "The AI provider did not answer, so there is no {}: {}",
            if mode == "draft_reply" {
                "draft"
            } else {
                "answer"
            },
            e
        ))),
    }
}

/// `GET /api/ai/usage` — what the AI has actually cost this account, and with whose key.
///
/// Four questions an owner asks and could not answer before: how much have I used this month, on what,
/// and how much of it ran on MY key rather than the platform's. Per-provider totals for the last thirty
/// days plus the most recent calls, so a surprise is visible as a number and as a row.
pub async fn usage(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
) -> Result<Json<serde_json::Value>, AppError> {
    // The account comes from the token the middleware accepted, exactly as the sibling handlers do.
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let by_provider: Vec<(String, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT provider,
                count(*)::int8,
                coalesce(sum(tokens_in), 0)::int8,
                coalesce(sum(tokens_out), 0)::int8,
                count(*) FILTER (WHERE platform_key)::int8
           FROM ai_usage
          WHERE tenant_id = $1 AND created_at > now() - interval '30 days'
          GROUP BY provider
          ORDER BY provider",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let recent: Vec<(
        chrono::DateTime<chrono::Utc>,
        String,
        String,
        i32,
        i32,
        bool,
        bool,
    )> = sqlx::query_as(
        "SELECT created_at, feature, provider, tokens_in, tokens_out, platform_key, ok
           FROM ai_usage
          WHERE tenant_id = $1
          ORDER BY created_at DESC
          LIMIT 20",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let providers: Vec<serde_json::Value> = by_provider
        .into_iter()
        .map(|(provider, calls, tin, tout, on_platform)| {
            serde_json::json!({
                "provider": provider,
                "calls": calls,
                "tokens_in": tin,
                "tokens_out": tout,
                "calls_on_platform_key": on_platform,
            })
        })
        .collect();

    let calls: Vec<serde_json::Value> = recent
        .into_iter()
        .map(|(at, feature, provider, tin, tout, platform, ok)| {
            serde_json::json!({
                "at": at.to_rfc3339(),
                "feature": feature,
                "provider": provider,
                "tokens_in": tin,
                "tokens_out": tout,
                "platform_key": platform,
                "ok": ok,
            })
        })
        .collect();

    // HONEST ABOUT A DEAD FEATURE: an account with no key anywhere sees an empty table and would read it as
    // "the AI is free". It is not free — it is off, and this says so.
    let has_own_key = !crate::provider_keys::model_keys(&state.db, tenant_id)
        .await
        .is_empty();
    let platform_available = ["DEEPSEEK_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"]
        .iter()
        .any(|v| {
            std::env::var(v)
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        });

    Ok(Json(serde_json::json!({
        "window_days": 30,
        "providers": providers,
        "recent": calls,
        "has_own_key": has_own_key,
        "platform_key_available": platform_available,
        "ai_running": has_own_key || platform_available,
    })))
}
