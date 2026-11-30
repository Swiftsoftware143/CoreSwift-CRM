use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct EmailCampaign {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub status: String,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct CampaignStep {
    pub id: Uuid,
    pub campaign_id: Uuid,
    pub step_order: i32,
    pub template_name: String,
    pub subject: Option<String>,
    pub body: String,
    pub delay_days: i32,
    /// How long a decision point waits after this step is sent before reading what the person did.
    /// NULL = the step is not a decision point and the sequence continues in order.
    pub branch_wait_hours: Option<i32>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct CampaignTrigger {
    pub id: Uuid,
    pub campaign_id: Uuid,
    pub tag_id: Uuid,
    pub trigger_type: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct CampaignEnrollment {
    pub id: Uuid,
    pub campaign_id: Uuid,
    pub entity_type: String,
    pub entity_id: Uuid,
    pub current_step: i32,
    pub total_steps: i32,
    pub status: String,
    pub next_send_at: Option<DateTime<Utc>>,
    /// The step just sent whose branch decision is due; NULL on the ordinary sequential path.
    pub branch_from_step: Option<i32>,
    /// Why a sequence stopped instead of completing (`replied`, …).
    pub stop_reason: Option<String>,
    pub started_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

// Request types

#[derive(Debug, Deserialize)]
pub struct CreateCampaignRequest {
    pub name: String,
    pub description: Option<String>,
    /// Optional tag name to auto-create trigger and sync with FunnelSwift
    pub funnelswift_tag: Option<String>,
    pub funnelswift_sync: Option<bool>,
    /// Steps to build (template_name, subject, body, delay_days)
    pub steps: Option<Vec<StepDefinition>>,
}

#[derive(Debug, Deserialize)]
pub struct StepDefinition {
    pub template_name: String,
    pub subject: Option<String>,
    pub body: String,
    pub delay_days: i32,
}

#[derive(Debug, Deserialize)]
pub struct UpdateCampaignRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AddStepRequest {
    /// POST /api/campaigns/steps is not campaign-scoped in the path: the caller names the campaign here.
    pub campaign_id: Uuid,
    pub step_order: Option<i32>,
    pub template_name: String,
    pub subject: Option<String>,
    pub body: String,
    pub delay_days: Option<i32>,
    /// Set this step as a DECISION POINT: after it is sent, wait this long, then read what the person
    /// did (opened / clicked / neither) and follow the branch rules. Omitted = fixed schedule.
    pub branch_wait_hours: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateStepRequest {
    pub template_name: Option<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
    pub delay_days: Option<i32>,
    pub step_order: Option<i32>,
    pub branch_wait_hours: Option<i32>,
}

/// One branch rule for a decision step ("if clicked -> send step 4").
#[derive(Debug, Deserialize)]
pub struct BranchRule {
    /// `clicked` | `opened` | `no_open` | `replied`
    pub condition: String,
    /// The step to send next; omitted with `replied` (a reply always stops the sequence).
    pub next_step_order: Option<i32>,
    pub label: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SaveBranchesRequest {
    pub step_order: i32,
    /// How long to wait after the step is sent before deciding.
    pub wait_hours: i32,
    pub branches: Vec<BranchRule>,
}

#[derive(Debug, Deserialize)]
pub struct CreateEngagementTriggerRequest {
    /// `opened` | `clicked` | `replied` | `no_open_within`
    pub trigger_type: String,
    /// For `clicked`: only count a click on a link whose URL contains this text.
    pub link_contains: Option<String>,
    /// For `no_open_within`: how many hours of silence counts.
    pub wait_hours: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct AddTriggerRequest {
    pub tag_id: Uuid,
    pub trigger_type: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BuildCampaignRequest {
    pub name: String,
    pub description: Option<String>,
    pub funnelswift_tag: Option<String>,
    pub funnelswift_sync: Option<bool>,
    pub steps: Vec<StepDefinition>,
}

#[derive(Debug, Deserialize)]
pub struct EnrollContactRequest {
    pub entity_type: Option<String>,
    pub entity_id: Uuid,
}

#[derive(Debug, Deserialize)]
pub struct UpdateEnrollmentRequest {
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SyncTagRequest {
    pub tag_name: String,
    pub action: String,
    pub source: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct BuildResult {
    pub campaign: EmailCampaign,
    pub steps: Vec<CampaignStep>,
    pub tag_id: Option<Uuid>,
    pub funnelswift_synced: bool,
    pub message: String,
}
