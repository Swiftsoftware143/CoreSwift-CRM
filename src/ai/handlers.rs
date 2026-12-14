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

/// The token catalogue as the model is told about it.
///
/// Kept to the tokens a DRAFT can honestly fill, in the same wording the editor shows, so the model
/// asks for the record instead of typing a value. The instruction is explicit about the two things
/// that go wrong: a typed name (wrong the moment the contact is renamed) and a typed phone number
/// (wrong the moment the Business Profile changes).
fn draft_token_prompt() -> String {
    let mut out = String::new();
    out.push_str(
        "TOKENS. When the reply refers to the person, the business or a link, write the TOKEN \
         instead of the value — do not type a name, a company, a phone number, an address, an email \
         address or a link. The tokens available (double braces):\n",
    );
    for t in crate::merge_tokens::CATALOG {
        // `object.*` is supplied by the sending surface and a reply has no object; offering it would
        // invite a token that renders empty.
        if t.token.starts_with("object.") {
            continue;
        }
        out.push_str(&format!("- {{{{{}}}}} — {}\n", t.token, t.label));
    }
    out.push_str(
        "\nExample opening: \"Hi {{contact.first_name}},\" — never \"Hi John,\". The signature is \
         added by the system, so do not write one.",
    );
    out
}

/// Everything between `{{` and `}}` removed, so a check for a typed name cannot match the token that
/// replaced it.
fn strip_tokens(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '{' && chars.get(i + 1) == Some(&'{') {
            let mut j = i + 2;
            while j < chars.len()
                && !(chars[j] == '}' && chars.get(j + 1) == Some(&'}'))
                && j - i < 100
            {
                j += 1;
            }
            if j < chars.len() {
                i = j + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Does `haystack` contain `needle` as a whole word (case-insensitive)?
fn contains_word(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.is_empty() {
        return false;
    }
    let hay = haystack.to_lowercase();
    let needle = needle.to_lowercase();
    let mut from = 0usize;
    while let Some(pos) = hay[from..].find(&needle) {
        let start = from + pos;
        let end = start + needle.len();
        let before_ok = hay[..start]
            .chars()
            .next_back()
            .map(|c| !c.is_alphanumeric())
            .unwrap_or(true);
        let after_ok = hay[end..]
            .chars()
            .next()
            .map(|c| !c.is_alphanumeric())
            .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        from = end;
    }
    false
}

/// A run of 7+ digits (with the usual separators) is a phone number, not prose.
fn contains_phone_number(text: &str) -> bool {
    let mut digits = 0usize;
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits += 1;
            if digits >= 7 {
                return true;
            }
        } else if !matches!(c, ' ' | '-' | '.' | '(' | ')' | '+') {
            digits = 0;
        }
    }
    false
}

/// Judge a finished draft: which tokens it used, which tokens are unknown, and every literal
/// personal detail it typed instead.
///
/// Returns `(flags, tokens_used, unresolved)`. A flag never edits the draft — David's rule is the
/// user can always edit, so this only tells them what to convert.
fn audit_draft(
    answer: &str,
    contact: Option<&crate::merge_tokens::ContactVars>,
    business_name: &str,
) -> (Vec<serde_json::Value>, Vec<String>, Vec<String>) {
    let mut flags: Vec<serde_json::Value> = Vec::new();
    let mut tokens_used: Vec<String> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();

    // Every token the draft contains, split into known and unknown.
    let chars: Vec<char> = answer.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '{' && chars.get(i + 1) == Some(&'{') {
            let mut j = i + 2;
            while j < chars.len()
                && !(chars[j] == '}' && chars.get(j + 1) == Some(&'}'))
                && j - i < 100
            {
                j += 1;
            }
            if j < chars.len() {
                let key: String = chars[i + 2..j].iter().collect();
                let key = key.trim().to_string();
                // KNOWN means "in the catalogue" (or a legacy bare name), not "starts with a known
                // namespace": `{{business.nope}}` begins with `business.` but no value can ever fill
                // it, so it is unresolved and must be named rather than passed off as a token.
                let in_catalogue = crate::merge_tokens::known_tokens()
                    .iter()
                    .any(|t| *t == key.as_str());
                let legacy = crate::merge_tokens::LEGACY.contains(&key.as_str());
                if in_catalogue || legacy {
                    tokens_used.push(key);
                } else {
                    unresolved.push(key);
                }
                i = j + 2;
                continue;
            }
        }
        i += 1;
    }
    tokens_used.sort();
    tokens_used.dedup();
    unresolved.sort();
    unresolved.dedup();

    // The text with tokens removed: a typed value can only hide in here.
    let plain = strip_tokens(answer);

    let mut push_flag = |kind: &str, text: String, token: &str, why: &str| {
        flags.push(serde_json::json!({
            "kind": kind,
            "text": text,
            "suggested_token": format!("{{{{{}}}}}", token),
            "reason": why,
        }));
    };

    if let Some(c) = contact {
        let first = c.first_name.trim();
        if first.chars().count() >= 2 && contains_word(&plain, first) {
            push_flag(
                "personal_name",
                first.to_string(),
                "contact.first_name",
                "The contact's first name is typed as text. The token follows a rename; the typed name will not.",
            );
        }
        let full = c.full_name();
        if full.chars().count() >= 3 && contains_word(&plain, &full) {
            push_flag(
                "personal_name",
                full.clone(),
                "contact.full_name",
                "The contact's full name is typed as text. Use the token so a correction reaches every message.",
            );
        }
        if !c.email.trim().is_empty() && contains_word(&plain, c.email.trim()) {
            push_flag(
                "email_address",
                c.email.trim().to_string(),
                "contact.email",
                "A literal email address is typed. Use the token so the address is never stale.",
            );
        }
    }
    if !business_name.trim().is_empty()
        && business_name.trim().chars().count() >= 3
        && contains_word(&plain, business_name.trim())
    {
        push_flag(
            "business_name",
            business_name.trim().to_string(),
            "business.name",
            "The business name is typed as text. The Business Profile is the one source; a typed name drifts from it.",
        );
    }
    if contains_phone_number(&plain) {
        push_flag(
            "phone_number",
            String::new(),
            "business.phone",
            "A phone number is typed as text. Change it once in Business Profile and let the token carry it.",
        );
    }

    (flags, tokens_used, unresolved)
}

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
    // TICKETS (David 2026-12-13). The helpdesk already had AI for drafting a reply and for learning
    // from resolved tickets, but nothing that ANSWERS a question about the queue itself. This arm reads
    // the account's own ticket rows — never another account's — and hands the model a listing with the
    // number, status, priority, assignee and last activity so "what is overdue" can be answered rather
    // than guessed at.
    let scope = r.scope.as_deref().unwrap_or("mail").trim().to_lowercase();
    if scope != "mail" && scope != "tickets" && scope != "all" {
        return Err(AppError::Validation(
            "Ask about mail, tickets, or both — nothing else.".into(),
        ));
    }
    if scope == "tickets" || scope == "all" {
        let limit = r.limit.unwrap_or(25).clamp(1, 50);
        const STOPS: &[&str] = &[
            "what",
            "when",
            "where",
            "which",
            "who",
            "whom",
            "whose",
            "why",
            "how",
            "did",
            "does",
            "was",
            "were",
            "has",
            "have",
            "had",
            "the",
            "and",
            "for",
            "from",
            "with",
            "that",
            "this",
            "these",
            "those",
            "about",
            "anything",
            "anyone",
            "everything",
            "someone",
            "please",
            "tell",
            "show",
            "find",
            "give",
            "there",
            "their",
            "them",
            "they",
            "into",
            "over",
            "under",
            "than",
            "then",
            "some",
            "much",
            "many",
            "last",
            "next",
            "says",
            "said",
            "ticket",
            "tickets",
            "open",
            "closed",
            "email",
            "mail",
            "messages",
            "message",
        ];
        let raw: Vec<String> = match r.query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            Some(q) => q.split_whitespace().map(str::to_string).collect(),
            None => question
                .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                .filter(|w| w.chars().count() >= 4)
                .filter(|w| !STOPS.contains(&w.to_lowercase().as_str()))
                .map(str::to_string)
                .collect(),
        };
        let mut pats: Vec<String> = Vec::new();
        for term in raw.iter().take(8) {
            let escaped = term
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let pat = format!("%{escaped}%");
            if !pats.contains(&pat) {
                pats.push(pat);
            }
        }
        let needles: Option<Vec<String>> = if pats.is_empty() { None } else { Some(pats) };

        let rows = sqlx::query(
            "SELECT t.number, t.subject, t.status, t.priority,                     coalesce(u.email, '') AS assignee, t.created_at, t.updated_at,                     coalesce(t.sentiment, '') AS sentiment,                     left(coalesce(t.description, ''), 400) AS excerpt                FROM tickets t LEFT JOIN users u ON u.id = t.assigned_to               WHERE t.tenant_id = $1                 AND ($2::text[] IS NULL OR t.subject ILIKE ANY($2)                      OR coalesce(t.description, '') ILIKE ANY($2)                      OR coalesce(t.contact_email, '') ILIKE ANY($2))               ORDER BY t.updated_at DESC NULLS LAST, t.created_at DESC               LIMIT $3",
        )
        .bind(tid)
        .bind(needles.clone())
        .bind(limit)
        .fetch_all(&s.db)
        .await
        .map_err(AppError::Database)?;

        let counts: Option<(i64, i64)> = sqlx::query_as(
            "SELECT count(*) FILTER (WHERE status <> 'closed' AND status <> 'solved')::int8,                     count(*)::int8 FROM tickets WHERE tenant_id = $1",
        )
        .bind(tid)
        .fetch_optional(&s.db)
        .await
        .map_err(AppError::Database)?;
        let (still_open, total) = counts.unwrap_or((0, 0));

        let mut listed = String::new();
        for row in &rows {
            let number: Option<i32> = row.try_get("number").ok();
            let subject: String = row.try_get("subject").unwrap_or_default();
            let status: String = row.try_get("status").unwrap_or_default();
            let priority: String = row.try_get("priority").unwrap_or_default();
            let assignee: String = row.try_get("assignee").unwrap_or_default();
            let sentiment: String = row.try_get("sentiment").unwrap_or_default();
            let updated: Option<chrono::DateTime<chrono::Utc>> = row.try_get("updated_at").ok();
            let excerpt: String = row.try_get("excerpt").unwrap_or_default();
            let excerpt = excerpt.split_whitespace().collect::<Vec<_>>().join(" ");
            listed.push_str(&format!(
                "- #{} [{}] {} — priority {}, {}, updated {}, {}\n  {}\n",
                number
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "(no number)".into()),
                status,
                if subject.trim().is_empty() {
                    "(no subject)"
                } else {
                    subject.trim()
                },
                priority,
                if assignee.is_empty() {
                    "unassigned".to_string()
                } else {
                    assignee
                },
                updated
                    .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| "never".into()),
                if sentiment.is_empty() {
                    "no sentiment".to_string()
                } else {
                    sentiment
                },
                if excerpt.is_empty() {
                    "(no description stored)"
                } else {
                    excerpt.as_str()
                }
            ));
        }
        // A WORD THAT MATCHES NOTHING MUST NOT HIDE THE QUEUE (measured 2026-12-13: "what is open and
        // overdue" filtered every row out on the word "overdue", so the model could only say no ticket
        // matched - exactly the moment a person most wants to see the queue). If the search found nothing
        // but tickets exist, fall back to the most recently touched rows and SAY that is what happened,
        // so the model judges from real rows instead of apologising.
        let mut rows = rows;
        let mut matched_nothing = false;
        if rows.is_empty() && needles.is_some() && total > 0 {
            matched_nothing = true;
            rows = sqlx::query(
                "SELECT t.number, t.subject, t.status, t.priority, \
                        coalesce(u.email, '') AS assignee, t.created_at, t.updated_at, \
                        coalesce(t.sentiment, '') AS sentiment, \
                        left(coalesce(t.description, ''), 400) AS excerpt \
                   FROM tickets t LEFT JOIN users u ON u.id = t.assigned_to \
                  WHERE t.tenant_id = $1 \
                  ORDER BY t.updated_at DESC NULLS LAST, t.created_at DESC \
                  LIMIT $2",
            )
            .bind(tid)
            .bind(limit)
            .fetch_all(&s.db)
            .await
            .map_err(AppError::Database)?;
            listed.clear();
            for row in &rows {
                let number: Option<i32> = row.try_get("number").ok();
                let subject: String = row.try_get("subject").unwrap_or_default();
                let status: String = row.try_get("status").unwrap_or_default();
                let priority: String = row.try_get("priority").unwrap_or_default();
                let assignee: String = row.try_get("assignee").unwrap_or_default();
                let sentiment: String = row.try_get("sentiment").unwrap_or_default();
                let updated: Option<chrono::DateTime<chrono::Utc>> = row.try_get("updated_at").ok();
                let excerpt: String = row.try_get("excerpt").unwrap_or_default();
                let excerpt = excerpt.split_whitespace().collect::<Vec<_>>().join(" ");
                listed.push_str(&format!(
                    "- #{} [{}] {} — priority {}, {}, updated {}, {}\n  {}\n",
                    number
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "(no number)".into()),
                    status,
                    if subject.trim().is_empty() {
                        "(no subject)"
                    } else {
                        subject.trim()
                    },
                    priority,
                    if assignee.is_empty() {
                        "unassigned".to_string()
                    } else {
                        assignee
                    },
                    updated
                        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| "never".into()),
                    if sentiment.is_empty() {
                        "no sentiment".to_string()
                    } else {
                        sentiment
                    },
                    if excerpt.is_empty() {
                        "(no description stored)"
                    } else {
                        excerpt.as_str()
                    }
                ));
            }
        }
        let listed = if listed.trim().is_empty() {
            "(no stored ticket matched this question and the queue is empty)".to_string()
        } else if matched_nothing {
            format!("(no ticket matched the words in the question, so these are the most recently touched rows instead)\n{listed}")
        } else {
            listed
        };

        let mut context = serde_json::Map::new();
        context.insert("kind".into(), json!("tickets"));
        context.insert("tickets_read".into(), json!(rows.len()));
        context.insert("open_tickets".into(), json!(still_open));
        context.insert("all_tickets".into(), json!(total));

        let ticket_prompt = format!(
            "The owner's question: {question}\n\nHelpdesk right now: {still_open} open of {total} ticket(s) in              total. The {} most recently touched ticket(s) matching this question, listed as number, status,              subject, priority, assignee, last update, sentiment and the first 400 characters of the              description:\n\n{listed}\n\nAnswer ONLY from these rows. If the answer is not in them, say which              ticket to open instead of guessing.",
            rows.len()
        );
        let system = "You answer questions about a helpdesk queue from the rows you are given. Never invent a                       ticket number, a status, an assignee or a promise. Nothing you say changes a ticket.";
        let answer = crate::ai::router::route_to_llm_tracked(
            &s.db,
            tid,
            "ticket_assistant",
            "deepseek",
            system,
            &ticket_prompt,
        )
        .await
        .map_err(AppError::Validation)?;
        return Ok(Json(json!({
            "answer": answer,
            "kind": "tickets",
            "tickets_read": rows.len(),
            "open_tickets": still_open,
            "all_tickets": total,
        })));
    }
    if mode == "draft_reply" && r.message_id.is_none() {
        return Err(AppError::Validation(
            "Pick a message first, then the assistant can draft a reply to it.".into(),
        ));
    }

    // NO DUPLICATED READINESS LOGIC (2026-12-13). This handler used to decide for itself whether the
    // account could run AI, and got it wrong twice: first it demanded the ACCOUNT's key while the router
    // falls back to the platform credential, so the assistant refused 503 "add a key" on an account where
    // the multi-action preview on the same screen answered 200 on the platform key. Then it grew its own
    // copy of the platform-env list, which still missed how the router resolves a credential, and refused
    // again on the live build. The router ALREADY answers with NO_AI_KEY_SENTENCE when nothing is
    // connected, so the honest rule is: do not pre-gate, call it, and turn that one sentence into a 503.
    // One owner for readiness means the two doors cannot disagree again.

    // ── CONTEXT: stored rows, tenant-scoped, built here and never supplied by the caller ──
    let mut context = serde_json::Map::new();
    let user_prompt: String;
    // The person the draft is addressed to, so the post-check can tell a TOKEN from a typed name
    // (kanban t_f88afff0).
    let mut draft_contact: Option<crate::merge_tokens::ContactVars> = None;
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
            if mode == "draft_reply" {
                let (first, last) = match from_name.as_deref() {
                    Some(n) if !n.trim().is_empty() => {
                        let mut it = n.trim().split_whitespace();
                        (
                            it.next().unwrap_or_default().to_string(),
                            it.collect::<Vec<_>>().join(" "),
                        )
                    }
                    _ => (String::new(), String::new()),
                };
                // Prefer the stored contact record when the address is known: that is the record the
                // tokens resolve to, and the flag check must judge against the same values.
                draft_contact = match crate::merge_tokens::ContactVars::load_by_email(
                    &s.db,
                    tid,
                    &from_address,
                )
                .await
                {
                    Some(c) => Some(c),
                    None => Some(crate::merge_tokens::ContactVars {
                        first_name: first,
                        last_name: last,
                        email: from_address.clone(),
                        ..Default::default()
                    }),
                };
            }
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
            // WHOLE-MAILBOX RETRIEVAL (David 2026-12-13: "the AI should be able to look at my whole
            // message box but we should create folders ... and then it should be able to look in the
            // folders not just the main inbox"). The old arm read the ten newest INBOX messages, so a
            // question about an invoice filed in a folder — or about anything older than the last ten
            // arrivals — could only be answered with silence or an invention. Now: every folder by
            // default, optionally narrowed to named folders, optionally filtered by words and by how
            // far back to look, with a snippet of each match so the model can attribute what it says.
            let limit = r.limit.unwrap_or(25).clamp(1, 50);
            let requested: Vec<String> = r
                .folders
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|f| f.trim().to_string())
                .filter(|f| !f.is_empty())
                .collect();

            // The folders this account actually has: the four the system owns plus every row the user
            // created. A requested name that matches none is REFUSED below rather than widened, because
            // "I searched Invoices" and "I searched everything" are different claims to make to an owner.
            let owned: Vec<String> = sqlx::query_scalar(
                "SELECT name FROM private_email_folders WHERE tenant_id = $1 ORDER BY name",
            )
            .bind(tid)
            .fetch_all(&s.db)
            .await
            .map_err(AppError::Database)?;
            let mut available: Vec<String> =
                vec!["inbox".into(), "sent".into(), "spam".into(), "trash".into()];
            for name in owned {
                if !available.iter().any(|a| a.eq_ignore_ascii_case(&name)) {
                    available.push(name);
                }
            }

            // LIKE patterns per requested folder, so asking for a folder also covers its children.
            let mut patterns: Option<Vec<String>> = None;
            if !requested.is_empty() {
                let mut pats = Vec::new();
                for want in &requested {
                    let hit = available
                        .iter()
                        .find(|a| a.eq_ignore_ascii_case(want))
                        .cloned();
                    let Some(name) = hit else {
                        return Err(AppError::Validation(format!(
                            "There is no \"{want}\" folder in this mailbox. Folders here: {}.",
                            available.join(", ")
                        )));
                    };
                    pats.push(name.clone());
                    pats.push(format!("{name}/%"));
                }
                patterns = Some(pats);
            }

            // WHAT TO LOOK FOR. An explicit `query` is used as given. When the caller only asked a
            // QUESTION ("everything about invoice 4021 since March"), the search terms are taken OUT OF
            // THE QUESTION — otherwise "the newest 25 messages" would be the answer to every question and
            // the whole-mailbox promise would be a claim rather than a behaviour. Question words and words
            // shorter than four characters are dropped because they match everything.
            const STOPWORDS: &[&str] = &[
                "what",
                "when",
                "where",
                "which",
                "who",
                "whom",
                "whose",
                "why",
                "how",
                "did",
                "does",
                "was",
                "were",
                "has",
                "have",
                "had",
                "the",
                "and",
                "for",
                "from",
                "with",
                "that",
                "this",
                "these",
                "those",
                "about",
                "anything",
                "anyone",
                "everything",
                "someone",
                "please",
                "tell",
                "show",
                "find",
                "give",
                "there",
                "their",
                "them",
                "they",
                "into",
                "over",
                "under",
                "than",
                "then",
                "some",
                "much",
                "many",
                "last",
                "next",
                "says",
                "said",
                "email",
                "mail",
                "messages",
                "message",
                "latest",
                "recent",
                "regarding",
                "want",
            ];
            let raw_terms: Vec<String> =
                match r.query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
                    Some(q) => q.split_whitespace().map(str::to_string).collect(),
                    None => question
                        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                        .filter(|w| w.chars().count() >= 4)
                        .filter(|w| !STOPWORDS.contains(&w.to_lowercase().as_str()))
                        .map(str::to_string)
                        .collect(),
                };
            // Escape the LIKE metacharacters, so typing "50%" asks for that text instead of turning the
            // search into a wildcard that matches the whole mailbox and is then summarised as an answer.
            // The backslash is LIKE's own default escape character, so no ESCAPE clause is needed — and a
            // hand-written ESCAPE clause is exactly how a two-character escape string got in here.
            let mut needles: Option<Vec<String>> = None;
            if !raw_terms.is_empty() {
                let mut pats: Vec<String> = Vec::new();
                for term in raw_terms.iter().take(8) {
                    let escaped = term
                        .replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_");
                    let pat = format!("%{escaped}%");
                    if !pats.contains(&pat) {
                        pats.push(pat);
                    }
                }
                needles = Some(pats);
            }
            let since = r
                .since_days
                .filter(|d| *d > 0)
                .map(|d| chrono::Utc::now() - chrono::Duration::days(d.min(3650)));

            let rows = sqlx::query(
                "SELECT folder, subject, from_address, from_name, received_at, \
                        left(coalesce(body_plain, snippet, ''), 500) AS excerpt \
                   FROM private_email_messages \
                  WHERE tenant_id = $1 \
                    AND ($2::text[] IS NULL OR folder LIKE ANY($2)) \
                    AND ($3::timestamptz IS NULL OR received_at >= $3) \
                    AND ($4::text[] IS NULL OR subject ILIKE ANY($4) \
                         OR from_address ILIKE ANY($4) \
                         OR coalesce(body_plain, '') ILIKE ANY($4)) \
                  ORDER BY received_at DESC \
                  LIMIT $5",
            )
            .bind(tid)
            .bind(patterns.clone())
            .bind(since)
            .bind(needles.clone())
            .bind(limit)
            .fetch_all(&s.db)
            .await
            .map_err(AppError::Database)?;

            let counts = crate::private_email::messages_handler::folder_counts(&s.db, tid)
                .await
                .map_err(AppError::Database)?;

            // THE SAME TRAP AS THE TICKET ARM (2026-12-13): a word that matches nothing must not hide the
            // mailbox. "What did anyone say about the retainer" filtered to zero rows on "retainer" and the
            // honest-but-useless answer was "no message matched". When the words find nothing, fall back to
            // the newest messages IN THE SAME SCOPE and say so, so the model reasons over real mail.
            let mut rows = rows;
            let mut matched_nothing = false;
            if rows.is_empty() && needles.is_some() {
                matched_nothing = true;
                rows = sqlx::query(
                    "SELECT folder, subject, from_address, from_name, received_at, \
                            left(coalesce(body_plain, snippet, ''), 500) AS excerpt \
                       FROM private_email_messages \
                      WHERE tenant_id = $1 \
                        AND ($2::text[] IS NULL OR folder LIKE ANY($2)) \
                        AND ($3::timestamptz IS NULL OR received_at >= $3) \
                      ORDER BY received_at DESC \
                      LIMIT $4",
                )
                .bind(tid)
                .bind(patterns.clone())
                .bind(since)
                .bind(limit)
                .fetch_all(&s.db)
                .await
                .map_err(AppError::Database)?;
            }

            let searched = if requested.is_empty() {
                "every folder".to_string()
            } else {
                format!("the folder(s): {}", requested.join(", "))
            };

            let mut listed = String::new();
            for row in &rows {
                let folder: String = row.try_get("folder").unwrap_or_default();
                let subject: String = row.try_get("subject").unwrap_or_default();
                let from_address: String = row.try_get("from_address").unwrap_or_default();
                let from_name: Option<String> = row.try_get("from_name").ok();
                let received_at: chrono::DateTime<chrono::Utc> = row
                    .try_get("received_at")
                    .unwrap_or_else(|_| chrono::Utc::now());
                let excerpt: String = row.try_get("excerpt").unwrap_or_default();
                let excerpt = excerpt.split_whitespace().collect::<Vec<_>>().join(" ");
                listed.push_str(&format!(
                    "- [{}] {} — {} — {}\n  {}\n",
                    folder,
                    received_at.format("%Y-%m-%d %H:%M"),
                    if subject.trim().is_empty() {
                        "(no subject)"
                    } else {
                        subject.trim()
                    },
                    match from_name.as_deref() {
                        Some(n) if !n.trim().is_empty() => n.trim().to_string(),
                        _ => from_address,
                    },
                    if excerpt.is_empty() {
                        "(no text stored for this message)"
                    } else {
                        excerpt.as_str()
                    }
                ));
            }
            // A model handed an empty list will answer anyway; say so instead of letting it fill the
            // silence with a plausible-sounding mailbox.
            let listed = if listed.trim().is_empty() {
                format!("(no stored message matched this question in {searched}, and there is no mail in that scope)")
            } else if matched_nothing {
                format!("(no stored message matched the words in the question, so these are the newest messages in {searched} instead)\n{listed}")
            } else {
                listed
            };

            context.insert("kind".into(), json!("mailbox"));
            context.insert("messages_read".into(), json!(rows.len()));
            context.insert("folders".into(), json!(counts.summary_sentence()));
            context.insert("searched".into(), json!(searched));

            user_prompt = format!(
                "The owner's question: {question}\n\nFolder counts right now: {}\n\n\
                 The {} newest stored message(s) matching this question, searched across {}, listed as \
                 folder, arrival, subject, sender and the first 500 characters of the body. The bodies \
                 are EXCERPTS, not whole messages: if the answer needs more of one message, say which \
                 one to open instead of guessing at what it says.\n\n{}",
                counts.summary_sentence(),
                rows.len(),
                searched,
                listed
            );
        }
    }

    // ── THE TOKEN CATALOGUE, GIVEN TO THE MODEL (kanban t_f88afff0) ─────────────────────────────
    // David's rule: the AI must use merge tokens for names, company and links instead of typing a
    // literal value, because a typed value is wrong the moment the record changes. The catalogue is
    // the SAME data the editor lists, so the model is never told about a token the sender cannot fill.
    let system_owned;
    let system: &str = if mode == "draft_reply" {
        system_owned = format!("{}\n\n{}", ASSISTANT_DRAFT_SYSTEM, draft_token_prompt());
        &system_owned
    } else {
        ASSISTANT_SYSTEM
    };

    let business_name = crate::business_profile::load(&s.db, tid)
        .await
        .display_name();

    match crate::ai::router::route_to_llm_tracked(
        &s.db,
        tid,
        "email_assistant",
        "deepseek",
        system,
        &user_prompt,
    )
    .await
    {
        Ok(answer) => {
            let (flags, tokens_used, unresolved) = if mode == "draft_reply" {
                audit_draft(&answer, draft_contact.as_ref(), &business_name)
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            Ok(Json(json!({
            "answer": answer,
            "mode": mode,
            "message_id": r.message_id,
            "context": context,
            // Every literal personal detail the model typed instead of a token, with the token that
            // would have carried it. The user can convert it or leave it — nothing here edits the
            // draft for them.
            "flags": flags,
            "tokens_used": tokens_used,
            "unresolved_tokens": unresolved,
            // A draft is text for a composer. Stated in the payload so no client can read this
            // response as "sent".
            "sent": false,
            })))
        }
        // THE ROUTER'S OWN SENTENCE GOES OUT VERBATIM when nothing is connected: "add a key in Settings"
        // tells a person what to do, while "the provider did not answer" makes them think it is broken.
        // Any other failure keeps the wrapped sentence, because then it really is a provider problem.
        Err(e) if e == NO_AI_KEY_SENTENCE => Err(AppError::ServiceUnavailable(e)),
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

// ────────────────────────────────────────────────────────────────────────────────────────────────
// PROVIDER REGISTRY SCREEN (kanban t_252d5e94): Settings -> AI
//
// David, 2026-12-08: "give them multiple options not just Claude but deep seek Kimi, Gemini pretty
// much all the major ones." Three routes back the screen, and every one of them is scoped to the
// account on the token:
//
//   GET  /api/ai/providers  the registry + this workspace's state (never the key itself)
//   POST /api/ai/provider   choose a provider, save its model / base URL / key
//   POST /api/ai/test       one cheap real call, answered with the provider's own words
//
// The owner-only Claude subscription is REFUSED here with a sentence for a customer workspace. It is
// not hidden from the dropdown and it is not a 404 — a control that is merely hidden is not an
// enforcement, and a customer who is told the reason can choose an API key instead of guessing.
// ────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, serde::Deserialize)]
pub struct SaveAiProviderRequest {
    /// The registry key: openai, deepseek, moonshot, google, xai, mistral, groq, openrouter,
    /// together, perplexity, custom, anthropic, claude_subscription.
    pub provider: String,
    /// Write-only. Never read back. Submitting the MASK the screen showed keeps the stored key.
    #[serde(default)]
    pub api_key: Option<String>,
    /// The model to use. Omitted/blank = the registry's default for this provider.
    #[serde(default)]
    pub model: Option<String>,
    /// Only honoured for a provider whose registry row says the base URL is editable (custom/local).
    #[serde(default)]
    pub base_url: Option<String>,
    /// True (default) also makes this the workspace's chosen provider.
    #[serde(default)]
    pub select: Option<bool>,
}

#[derive(Debug, serde::Deserialize)]
pub struct TestAiProviderRequest {
    /// Defaults to the workspace's chosen provider.
    #[serde(default)]
    pub provider: Option<String>,
}

/// `GET /api/ai/providers` — every provider the registry knows, plus what THIS workspace has set.
///
/// The key is never present: `key_masked` is the same three-and-three mask the credential screens use,
/// and `key_set` is the boolean a screen actually needs.
pub async fn providers(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::middleware::require_account_admin(&c)?;
    use sqlx::Row;
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let owner = crate::ai::registry::is_owner_workspace(&s.db, tid).await;
    let registry = crate::ai::registry::all(&s.db).await;

    let chosen: Option<String> =
        sqlx::query_scalar::<_, Option<String>>("SELECT ai_provider FROM tenants WHERE id = $1")
            .bind(tid)
            .fetch_optional(&s.db)
            .await
            .ok()
            .flatten()
            .flatten();

    let rows = sqlx::query(
        "SELECT provider, api_key, base_url, model, is_active
           FROM provider_keys
          WHERE tenant_id = $1",
    )
    .bind(tid)
    .fetch_all(&s.db)
    .await
    .unwrap_or_default();

    let mut items = Vec::with_capacity(registry.len());
    for p in &registry {
        let row = rows
            .iter()
            .find(|r| r.get::<String, _>("provider").eq_ignore_ascii_case(&p.key));

        let (key_set, key_masked, workspace_base_url, model, is_active) = match row {
            Some(r) => {
                let sealed: String = r.get("api_key");
                let plain = crate::secret_box::open(tid, &sealed);
                let key_set = !plain.trim().is_empty();
                (
                    key_set,
                    if key_set {
                        crate::provider_keys::handlers::mask_key(&plain)
                    } else {
                        String::new()
                    },
                    r.try_get::<Option<String>, _>("base_url").ok().flatten(),
                    r.try_get::<Option<String>, _>("model").ok().flatten(),
                    r.try_get::<bool, _>("is_active").ok().unwrap_or(true),
                )
            }
            None => (false, String::new(), None, None, true),
        };

        // The platform credential is what makes the AI work out of the box; a screen that hid that
        // would leave an owner wondering why calls succeed with no key of their own.
        let platform_key = crate::provider_keys::platform_key_for(&p.key).is_some();
        let refused = p.owner_only && !owner;

        items.push(json!({
            "key": p.key,
            "label": p.label,
            "adapter": p.adapter,
            "note": p.note,
            "models": p.models,
            "model_default": p.model_default,
            "model": model,
            "base_url": p.base_url,
            "base_url_editable": p.base_url_editable,
            "workspace_base_url": workspace_base_url,
            "key_set": key_set,
            "key_masked": key_masked,
            "key_required": p.key_required,
            "owner_only": p.owner_only,
            "selectable": !refused,
            "refused_reason": if refused { Some(p.owner_only_sentence()) } else { None },
            "chosen": chosen.as_deref().map(|c| c.eq_ignore_ascii_case(&p.key)).unwrap_or(false),
            "configured": if p.key_required { key_set } else { owner },
            "on_platform_key": platform_key && !key_set && !p.owner_only,
            "is_active": is_active,
        }));
    }

    Ok(Json(json!({
        "chosen": chosen,
        "owner_workspace": owner,
        "items": items,
    })))
}

/// `POST /api/ai/provider` — save this workspace's choice: provider, model, key, base URL.
///
/// One write path for all four fields, because the screen has one Save. The key is sealed with the
/// same `secret_box` the credential screens use, and a submitted MASK keeps the stored key (the screen
/// round-trips what it showed).
pub async fn save_provider(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<SaveAiProviderRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let provider = crate::ai::registry::get(&s.db, r.provider.trim())
        .await
        .ok_or_else(|| {
            AppError::Validation(format!(
                "'{}' is not an AI provider this app knows.",
                r.provider
            ))
        })?;

    // THE OWNER-ONLY DOOR, shut in the handler. The dropdown still shows it (with its sentence) so a
    // customer can read WHY, but a request that asks for it is refused here, not merely discouraged.
    let owner = crate::ai::registry::is_owner_workspace(&s.db, tid).await;
    if provider.owner_only && !owner {
        return Err(AppError::ForbiddenReason(provider.owner_only_sentence()));
    }

    let submitted_key = r
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(|k| k.to_string());

    let existing: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT api_key, base_url, model FROM provider_keys WHERE tenant_id = $1 AND provider = $2",
    )
    .bind(tid)
    .bind(&provider.key)
    .fetch_optional(&s.db)
    .await?;

    // A round-tripped mask is not a key: keep what is stored.
    let key_after = match (&submitted_key, &existing) {
        (Some(submitted), Some((stored, _, _))) => {
            let plain = crate::secret_box::open(tid, stored);
            if !plain.trim().is_empty()
                && crate::provider_keys::handlers::mask_key(&plain) == *submitted
            {
                stored.clone()
            } else {
                crate::secret_box::seal(tid, submitted)?
            }
        }
        (Some(submitted), None) => crate::secret_box::seal(tid, submitted)?,
        (None, Some((stored, _, _))) => stored.clone(),
        (None, None) => String::new(),
    };

    if provider.key_required && key_after.trim().is_empty() {
        return Err(AppError::Validation(format!(
            "Paste your {} API key first — without a key there is nothing to call.",
            provider.label
        )));
    }

    // The base URL belongs to the provider unless its row says the customer may set it.
    let base_url = match r
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        Some(b) if provider.base_url_editable => {
            let trimmed = b.trim_end_matches('/').to_string();
            if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
                return Err(AppError::Validation(
                    "The base URL must start with http:// or https:// — that is where the app will send the request."
                        .into(),
                ));
            }
            // A CUSTOMER's endpoint is public outbound: https only, and never an address inside this
            // deployment. The owner's own workspace is the one exemption — its custom endpoint is the
            // model server on this host (measured: http://127.0.0.1:8300/v1).
            if !owner {
                if !trimmed.starts_with("https://") {
                    return Err(AppError::Validation(
                        "Your custom endpoint must use https:// — the app sends your key there, so a plain http address is refused."
                            .into(),
                    ));
                }
                if let Err(e) = crate::security::ssrf::check_url(&trimmed) {
                    let why = e.to_string().replace("webhook_url", "your custom endpoint");
                    return Err(AppError::Validation(why));
                }
            }
            Some(trimmed)
        }
        Some(_) => existing.as_ref().and_then(|(_, b, _)| b.clone()),
        None => existing.as_ref().and_then(|(_, b, _)| b.clone()),
    };

    if provider.key == "custom" && base_url.as_deref().unwrap_or("").is_empty() {
        return Err(AppError::Validation(
            "Give the custom endpoint's base URL (a public https address, for example https://ai.example.com/v1) and the model it serves."
                .into(),
        ));
    }

    let model = r
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| m.to_string())
        .or_else(|| existing.as_ref().and_then(|(_, _, m)| m.clone()));

    if provider.key == "custom" && model.as_deref().unwrap_or("").is_empty() {
        return Err(AppError::Validation(
            "Name the model your custom endpoint serves (for example llama-3.2-1b-instruct)."
                .into(),
        ));
    }

    sqlx::query(
        "INSERT INTO provider_keys (tenant_id, provider, api_key, base_url, model, is_active, scope)
         VALUES ($1, $2, $3, $4, $5, true, 'tenant')
         ON CONFLICT (tenant_id, provider) DO UPDATE
            SET api_key = EXCLUDED.api_key,
                base_url = COALESCE(EXCLUDED.base_url, provider_keys.base_url),
                model = COALESCE(EXCLUDED.model, provider_keys.model),
                is_active = true,
                updated_at = now()",
    )
    .bind(tid)
    .bind(&provider.key)
    .bind(&key_after)
    .bind(&base_url)
    .bind(&model)
    .execute(&s.db)
    .await?;

    if r.select.unwrap_or(true) {
        // The choice is written to the workspace's own row, where the CHECK constraint
        // `ai_provider_subscription_owner_only` refuses the owner's subscription for a customer
        // workspace even if this handler were bypassed. A constraint that fires is still a refusal
        // a person must be able to READ: without this arm it surfaced as a bare 500 "Database
        // error" (measured live 2026-12-08), which reads as a broken app rather than as a rule.
        let written = sqlx::query("UPDATE tenants SET ai_provider = $2 WHERE id = $1")
            .bind(tid)
            .bind(&provider.key)
            .execute(&s.db)
            .await;
        if let Err(e) = written {
            if e.to_string()
                .contains("ai_provider_subscription_owner_only")
            {
                return Err(AppError::ForbiddenReason(provider.owner_only_sentence()));
            }
            return Err(AppError::Database(e));
        }
    }

    // Read back through the mask, so the response says exactly what the screen will show next.
    let stored: Option<String> = sqlx::query_scalar(
        "SELECT api_key FROM provider_keys WHERE tenant_id = $1 AND provider = $2",
    )
    .bind(tid)
    .bind(&provider.key)
    .fetch_optional(&s.db)
    .await?;
    let plain = stored
        .map(|s| crate::secret_box::open(tid, &s))
        .unwrap_or_default();

    Ok(Json(json!({
        "provider": provider.key,
        "label": provider.label,
        "key_set": !plain.trim().is_empty(),
        "key_masked": if plain.trim().is_empty() { String::new() } else { crate::provider_keys::handlers::mask_key(&plain) },
        "model": model,
        "base_url": base_url,
        "chosen": r.select.unwrap_or(true),
    })))
}

/// `POST /api/ai/test` — one cheap REAL call, printed with the provider's own words.
///
/// A screen that says "Saved" and never calls anything is how a customer ends up believing the AI is
/// on when their key is wrong. This makes the smallest call the provider allows and answers with its
/// text, or with its refusal, verbatim.
pub async fn test_provider(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<TestAiProviderRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let wanted = match r
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(p) => p.to_string(),
        None => {
            sqlx::query_scalar::<_, Option<String>>("SELECT ai_provider FROM tenants WHERE id = $1")
                .bind(tid)
                .fetch_optional(&s.db)
                .await
                .ok()
                .flatten()
                .flatten()
                .unwrap_or_else(|| "deepseek".to_string())
        }
    };

    // A refusal here is a 400/403 with the same sentence the screen showed, never a silent no-op.
    let rt = match crate::ai::registry::runtime_for(&s.db, tid, &wanted).await {
        Ok(rt) => rt,
        Err(sentence) => {
            let refused_owner_only = sentence.contains("not available to a customer workspace");
            return Err(if refused_owner_only {
                AppError::ForbiddenReason(sentence)
            } else {
                AppError::BadRequest(sentence)
            });
        }
    };

    let started = std::time::Instant::now();
    let system =
        "You are a connectivity test for an email assistant. Answer in one short sentence.";
    let user = "Reply with: my model is working.";
    let outcome = crate::ai::registry::draft(tid, &rt, system, user, 32).await;
    let ms = started.elapsed().as_millis() as i64;

    let provider = rt.provider.key.clone();
    let model = rt.model.clone();
    let on_platform = rt.on_platform;

    match outcome {
        Ok(answer) => {
            crate::ai::router::record_usage(
                &s.db,
                tid,
                "provider_test",
                &provider,
                &model,
                answer.tokens_in,
                answer.tokens_out,
                on_platform,
                true,
                None,
            )
            .await;
            Ok(Json(json!({
                "ok": true,
                "provider": provider,
                "label": rt.provider.label,
                "model": model,
                "answer": answer.text,
                "ms": ms,
                "platform_key": on_platform,
            })))
        }
        Err(e) => {
            crate::ai::router::record_usage(
                &s.db,
                tid,
                "provider_test",
                &provider,
                &model,
                0,
                0,
                on_platform,
                false,
                Some(&e),
            )
            .await;
            Ok(Json(json!({
                "ok": false,
                "provider": provider,
                "label": rt.provider.label,
                "model": model,
                "error": e,
                "ms": ms,
                "platform_key": on_platform,
            })))
        }
    }
}

#[cfg(test)]
mod draft_audit_tests {
    use super::audit_draft;
    use crate::merge_tokens::ContactVars;

    fn contact() -> ContactVars {
        ContactVars {
            first_name: "John".into(),
            last_name: "Smith".into(),
            email: "john@example.invalid".into(),
            phone: "+1 305 555 0199".into(),
            company: "Northwind".into(),
            job_title: String::new(),
        }
    }

    /// The acceptance shape (kanban t_f88afff0): a draft that uses the tokens raises NO flag, so the
    /// operator is not nagged about a draft that is already correct.
    #[test]
    fn a_tokenized_draft_raises_no_flags() {
        let answer = "Hi {{contact.first_name}},\n\nThanks for reaching out — Dana will follow up \
                      from {{business.name}} shortly.\n\n{{sender.name}}";
        let (flags, tokens_used, unresolved) = audit_draft(answer, Some(&contact()), "Northwind");
        assert!(flags.is_empty(), "flags: {flags:?}");
        assert!(unresolved.is_empty(), "unresolved: {unresolved:?}");
        assert!(tokens_used.contains(&"contact.first_name".to_string()));
        assert!(tokens_used.contains(&"business.name".to_string()));
        assert!(tokens_used.contains(&"sender.name".to_string()));
    }

    /// The literal the task names: `Hi John,` must come back as a flag naming the token that would
    /// have carried it — flagged, never silently rewritten.
    #[test]
    fn a_literal_first_name_is_flagged() {
        let (flags, _, _) = audit_draft(
            "Hi John,\n\nThanks for your note.",
            Some(&contact()),
            "Northwind",
        );
        assert!(
            flags.iter().any(|f| f["kind"] == "personal_name"
                && f["suggested_token"] == "{{contact.first_name}}"),
            "flags: {flags:?}"
        );
    }

    /// A typed phone number is the other literal the task names (the Business Profile owns it).
    #[test]
    fn a_literal_phone_number_is_flagged() {
        let (flags, _, _) = audit_draft(
            "Call me on +1 305 555 0123 any time.",
            Some(&contact()),
            "Northwind",
        );
        assert!(
            flags.iter().any(|f| f["kind"] == "phone_number"),
            "flags: {flags:?}"
        );
    }

    /// A token the catalogue does not know is reported as unresolved instead of being mailed as
    /// literal braces.
    #[test]
    fn an_unknown_token_is_unresolved() {
        let (_, _, unresolved) = audit_draft(
            "Hi {{contact.first_name}}, see {{business.nope}}",
            Some(&contact()),
            "",
        );
        assert_eq!(unresolved, vec!["business.nope".to_string()]);
    }
}
