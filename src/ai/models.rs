//! AI models — input/output structs for all AI-powered endpoints.
//! These feed the event-driven orchestration engine with intelligent decisions.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

// NOTE (kanban t_4b6f1a5c): the AI request structs used to REQUIRE a client-supplied
// `tenant_id` while every handler resolved the tenant from the JWT claims (`c.aid`) and
// ignored the body field. Nothing called these routes, so it never showed — the first caller
// got `422 missing field tenant_id`. The tenant is never taken from the body on this router:
// that would let one account read another's contacts. The field is gone, not defaulted.

// ── Lead Prioritization ──

#[derive(Debug, Deserialize)]
pub struct PrioritizeRequest {
    pub limit: Option<i32>,
}

pub struct PrioritizedContact {
    pub contact_id: Uuid,
    pub name: String,
    pub email: String,
    pub score: i32,
    pub health_score: i32,
    pub risk_level: String,
    pub last_activity: Option<String>,
    pub days_inactive: i32,
    pub priority_score: f64, // composite: (score * 0.4) + (100-health) * 0.3 + days_inactive * 0.2 + engagement * 0.1
    pub recommended_action: String, // "re-engage_email", "checklist_stage", "human_callback", "downgrade"
}

// ── Win Prediction ──

#[derive(Debug, Deserialize)]
pub struct PredictRequest {
    pub contact_id: Uuid,
}

pub struct WinPrediction {
    pub contact_id: Uuid,
    pub business_name: String,
    pub win_probability: f64,
    pub expected_value: f64,
    pub key_signals: Vec<String>, // positive signals: "email.opened", "feature_used", "login"
    pub warning_signals: Vec<String>, // negative: "days_inactive", "support_ticket", "failed_action"
    pub recommendation: String,
}

// ── Message Composition (AI-written follow-up copy) ──

#[derive(Debug, Deserialize)]
pub struct ComposeMessageRequest {
    pub contact_id: Uuid,
    pub context: String, // "abandoned_signup", "inactive_trial", "checklist_stage_2", "churn_risk", "renewal"
    pub channel: String, // "email" or "sms"
    pub tone: Option<String>, // "professional", "friendly", "urgent"
}

#[derive(Debug, Serialize)]
pub struct ComposedMessage {
    pub subject: Option<String>,
    pub body: String,
    pub message_id: Uuid,
}

// ── Channel Suggestion ──

#[derive(Debug, Deserialize)]
pub struct ChannelRequest {
    pub contact_id: Uuid,
    pub context: String,
}

#[derive(Debug, Serialize)]
pub struct ChannelSuggestion {
    pub recommended_channel: String,
    pub confidence: f64,
    pub reason: String,
}

// ── Timing Optimization ──

#[derive(Debug, Deserialize)]
pub struct TimingRequest {
    pub contact_id: Uuid,
}

#[derive(Debug, Serialize)]
pub struct TimingSuggestion {
    pub recommended_hour: u8,
    pub recommended_day: String,
    pub best_window: String,
    pub confidence: f64,
    pub reason: String,
}

// ── Churn Risk Assessment ──

#[derive(Debug, Deserialize)]
pub struct ChurnRequest {
    pub contact_id: Uuid,
}

#[derive(Debug, Serialize)]
pub struct ChurnAssessment {
    pub contact_id: Uuid,
    pub churn_probability: f64,
    pub risk_tier: String,
    pub age_days: i64,
    pub inactivity_days: i64,
    pub signals_count: i32,
    pub intervention: String,
    pub priority: String,
}

// ── Campaign Recommendation ──

#[derive(Debug, Deserialize)]
pub struct CampaignRequest {
    pub campaign_goal: String, // "trial_conversion", "reactivation", "upsell", "retention"
}

#[derive(Debug, Serialize)]
pub struct CampaignRecommendation {
    pub target_count: i64,
    pub recommended_template: String,
    pub ai_message: String,
    pub segments: Vec<CampaignSegment>,
}

#[derive(Debug, Serialize)]
pub struct CampaignSegment {
    pub name: String,
    pub count: i64,
    pub avg_health_score: f64,
    pub recommended_offer: String,
}

// ── Email-aware assistant (kanban t_13b99a22) ──

/// `POST /api/ai/assistant` — a question about the account's OWN mail.
///
/// The context is never supplied by the client: the server reads it from `private_email_messages`
/// scoped to the account on the token. A caller cannot hand the model a subject or a promise it
/// would then repeat as fact.
#[derive(Debug, Deserialize)]
pub struct AssistantRequest {
    /// The message to answer about. Absent means "search the account's whole mailbox".
    pub message_id: Option<Uuid>,
    pub question: String,
    /// `answer` (default) answers the question; `draft_reply` writes a reply the human may send.
    /// Either way nothing is sent: the only sender in the product is `POST /private-email/...`.
    pub mode: Option<String>,
    /// THE WHOLE MAILBOX, NOT JUST THE INBOX (David 2026-12-13: "the AI should be able to look at my
    /// whole message box but we should create folders ... and then it should be able to look in the
    /// folders not just the main inbox"). `folders` narrows the search to the named folders — the
    /// console sends the user's choice, and an empty list means every folder. A name that matches no
    /// folder is a REFUSAL, never silently widened to everything, because "I searched Invoices" and
    /// "I searched everything" are different answers to the same question.
    pub folders: Option<Vec<String>>,
    /// Words to look for in the subject, sender or body. Absent means "the newest messages".
    pub query: Option<String>,
    /// How far back to look, in days. Absent means the newest `limit` messages.
    pub since_days: Option<i64>,
    /// How many messages to put in front of the model. Capped at 50 so one question cannot pull the
    /// whole mailbox into a paid call.
    pub limit: Option<i64>,
    /// WHAT THE QUESTION IS ABOUT: `mail` (default), `tickets`, or `all`.
    ///
    /// David 2026-12-13: "does this AI assistant deal with the tickets too". It drafted ticket replies
    /// and learned from resolved ones, but it could not ANSWER anything about the helpdesk — so "what is
    /// overdue" or "what did we promise on ticket 4021" had no door. `tickets` points the same retrieval
    /// at the ticket rows, and `all` looks at both and says which is which.
    pub scope: Option<String>,
}
