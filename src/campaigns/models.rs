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
    /// The campaign STARTS when one of this workspace's deals is won (kanban t_a43781bc).
    /// Off by default: a migration must not make an existing campaign start mailing people.
    pub enrol_on_deal_won: bool,
    /// Where the review is left, bound as `{{review_link}}` by `campaigns::render`.
    pub review_url: Option<String>,
    /// A confirmed booking STOPS this contact's active enrolment here (the reminder ladder).
    pub stop_on_booking: bool,
    /// A confirmed booking ENROLS the contact here (the confirmed sequence).
    pub enrol_on_booking: bool,
    /// An operator-recorded no-show enrols the contact here (the re-book arm).
    pub enrol_on_no_show: bool,
    /// The signature THIS sequence appends (kanban t_f88afff0). NULL = the workspace default.
    pub signature_id: Option<Uuid>,
    /// The From identity this sequence sends as (kanban t_198daf74). NULL = the workspace identity.
    pub from_address: Option<String>,
    pub from_name: Option<String>,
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
    /// How this step is delivered: `email` (the default every pre-existing step keeps) or `sms`.
    /// An `sms` step sends `body` as the text to the contact's phone number; the subject is ignored.
    pub channel: String,
    /// One-line purpose of this email, shown beside the internal title so the operator can see
    /// which email to write. NULL on steps created before the onboarding chain.
    pub purpose: Option<String>,
    /// How long a decision point waits after this step is sent before reading what the person did.
    /// NULL = the step is not a decision point and the sequence continues in order.
    pub branch_wait_hours: Option<i32>,
    /// Which ARM of the journey this step belongs to (migration 260): `ladder` is the day-delay chase,
    /// `post_booking` the confirmation arm entered on a confirmed booking, `post_noshow` the re-book
    /// arm entered only when a booked demo was not attended. One campaign holds all three.
    pub phase: String,
    /// What `delay_days` is counted from: `previous` (the historical gap after the last send) or
    /// `booking_start` (the booked slot, so "the day before" means what it says).
    pub delay_anchor: String,
    /// Why this step cannot send — e.g. the IncentiveSwift campaign it links to has ended (kanban
    /// t_e85434ec). Set by the runner when it pauses the message; cleared when the step sends.
    #[serde(default)]
    pub link_issue: Option<String>,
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
    /// Start this sequence when a canonical event with this name arrives (spec C). Optional and
    /// DRAFT-safe: nothing is enrolled while the campaign is a draft.
    #[serde(default)]
    pub trigger_event: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StepDefinition {
    pub template_name: String,
    pub subject: Option<String>,
    pub body: String,
    pub delay_days: i32,
    /// `email` (default) or `sms`. Optional so every existing caller keeps working and a campaign
    /// step that does not name a channel is an email, exactly as before.
    #[serde(default)]
    pub channel: Option<String>,
    /// One-line purpose; optional so every existing caller keeps working.
    #[serde(default)]
    pub purpose: Option<String>,
}

/// PATCH /api/campaigns/{id}.
///
/// `deny_unknown_fields` is deliberate (Giraudy CEO report, 2026-12-27): the struct used to accept
/// any key and silently drop it, so `PATCH {"steps": [...]}` answered 200 with the steps untouched
/// and the caller believed the edit had saved. An unknown field is now refused by name.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCampaignRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    /// The deal-won trigger: `true` asks every contact whose deal is won, `false` stops new asks.
    /// Absent leaves it exactly as it was (an edit of the name must not switch a trigger on).
    pub enrol_on_deal_won: Option<bool>,
    /// The review address bound as `{{review_link}}`. An empty string CLEARS it (and is refused
    /// while the deal-won trigger is on, because the ask would then point nowhere).
    pub review_url: Option<String>,
    /// Stop this contact's reminder enrolment the moment a booking is confirmed.
    pub stop_on_booking: Option<bool>,
    /// Enrol the contact into this campaign when a booking is confirmed.
    pub enrol_on_booking: Option<bool>,
    /// Enrol the contact into this campaign when an operator records a no-show.
    pub enrol_on_no_show: Option<bool>,
    /// The signature this sequence appends (kanban t_f88afff0). An empty string returns it to the
    /// workspace default; absent leaves it as it was.
    pub signature_id: Option<String>,
    /// The From address this sequence sends as (kanban t_198daf74). An empty string CLEARS it back to
    /// the workspace identity; absent leaves it as it was. Must sit on a verified sending domain of
    /// this workspace (or be one of its active mailboxes), else the save is refused with the domain
    /// named.
    pub from_address: Option<String>,
    /// The From display name ("David Giraudy, Publisher, Boca Luxe Ledger"). An empty string clears.
    pub from_name: Option<String>,
    /// Edits to the campaign's own steps, applied in the same call (Giraudy CEO report,
    /// 2026-12-27): each entry names the step by `id` and only the fields present change. An id
    /// that is not a step of THIS campaign is refused — never skipped.
    pub steps: Option<Vec<CampaignStepEdit>>,
}

/// One step edit inside `PATCH /api/campaigns/{id}`'s `steps` array.
///
/// The read-only identity fields a caller may echo back from `GET /api/campaigns/{id}` are
/// accepted (`campaign_id`, `created_at`, `phase`, `delay_anchor`) so a whole step object works;
/// `campaign_id`, `phase` and `delay_anchor` must MATCH the stored row or the whole call is
/// refused — this door edits wording and timing, not which arm of the journey a step belongs to.
/// Anything else unknown is refused by name.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignStepEdit {
    pub id: Uuid,
    pub template_name: Option<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
    pub delay_days: Option<i32>,
    pub step_order: Option<i32>,
    pub channel: Option<String>,
    pub purpose: Option<String>,
    pub branch_wait_hours: Option<i32>,
    /// Echo fields from `GET /api/campaigns/{id}` — checked, never written.
    pub campaign_id: Option<Uuid>,
    pub phase: Option<String>,
    pub delay_anchor: Option<String>,
    pub created_at: Option<String>,
}

/// POST /api/campaigns/review-request — build the review-request sequence in one call.
///
/// Two steps, not a builder: ask, wait, remind once. A reply stops it (the engine's inbound rule),
/// and the campaign's own opt-out stops it before the reminder — neither is re-implemented here.
#[derive(Debug, Deserialize)]
pub struct CreateReviewRequest {
    /// Where the review is actually left (a Google / Trustpilot / industry page). Required.
    pub review_url: String,
    /// Days before the single reminder. Default 3, allowed 1..=30.
    pub wait_days: Option<i32>,
    /// Campaign name; defaults to "Review request".
    pub name: Option<String>,
    /// Optional first-ask wording. `{{review_link}}`, `{{first_name}}` and `{{brand_name}}` bind.
    pub ask_subject: Option<String>,
    pub ask_body: Option<String>,
    /// Optional reminder wording.
    pub reminder_subject: Option<String>,
    pub reminder_body: Option<String>,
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
    /// `email` (default) or `sms`. Omitted = email, so every existing caller is unchanged.
    pub channel: Option<String>,
    /// One-line purpose of this email (shown beside its internal title).
    pub purpose: Option<String>,
    /// Set this step as a DECISION POINT: after it is sent, wait this long, then read what the person
    /// did (opened / clicked / neither) and follow the branch rules. Omitted = fixed schedule.
    pub branch_wait_hours: Option<i32>,
}

/// PATCH/PUT /api/campaigns/{id}/steps/{step_id} and PATCH /api/campaigns/steps/{step_id}.
/// `deny_unknown_fields` so a field this door cannot write is refused by name, never 200-ignored.
#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct UpdateStepRequest {
    pub template_name: Option<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
    pub delay_days: Option<i32>,
    pub step_order: Option<i32>,
    /// `email` or `sms`; absent leaves the step's channel exactly as it was.
    pub channel: Option<String>,
    /// One-line purpose; absent leaves it as it was.
    pub purpose: Option<String>,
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

/// `deny_unknown_fields` so a field this door cannot write is refused by name,
/// never answered 200 and silently dropped (same rule as the campaign and step PATCH bodies).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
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
