//! Traits CoreSwift implements so the canvas can read contacts and act on them.
//! Nothing here talks to a network by itself: every side effect goes through
//! one of these traits, which is also what makes test runs side-effect free.

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Arc;

#[derive(Debug, Clone, thiserror::Error, Serialize)]
#[error("{message}")]
pub struct HostError {
    pub message: String,
    /// True for timeouts and 5xx: the step is retried with the same idempotency key.
    pub retryable: bool,
}

impl HostError {
    pub fn retryable(msg: impl Into<String>) -> Self {
        Self { message: msg.into(), retryable: true }
    }
    pub fn fatal(msg: impl Into<String>) -> Self {
        Self { message: msg.into(), retryable: false }
    }
    pub fn not_connected(what: &str) -> Self {
        Self::fatal(format!("{what} is not connected for this account"))
    }
}

pub type HostResult<T> = Result<T, HostError>;

/// What the canvas needs to know about a contact.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Contact {
    pub id: String,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Custom and standard fields by key (city, birthday, last_activity_at...).
    #[serde(default)]
    pub fields: Map<String, Value>,
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default)]
    pub score_band: Option<String>,
    #[serde(default)]
    pub owner_id: Option<String>,
    /// IANA name, e.g. "America/New_York".
    #[serde(default)]
    pub timezone: Option<String>,
    /// Unsubscribed from email. The executor skips marketing email for them.
    #[serde(default)]
    pub email_opted_out: bool,
}

impl Contact {
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailRequest {
    pub contact_id: String,
    pub subject: String,
    pub body: String,
    pub from_name: Option<String>,
    pub template_id: Option<String>,
    pub marketing: bool,
    /// Same key on a retry: the mailer must not send twice.
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRequest {
    pub contact_id: String,
    pub title: String,
    pub due_at: Option<DateTime<Utc>>,
    pub assign_to: Option<String>,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Email,
    Sms,
    Voice,
}

/// Answer from CoreSwift's message cap (Dec 28 defaults: 2 a day, 5 a week;
/// within that 1 marketing text a day, 3 a week).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum CapDecision {
    Allow,
    /// Over the cap. The block runs again at this time.
    DeferUntil(DateTime<Utc>),
    /// Never send (opted out, no address). The block is skipped.
    Skip(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LookupItem {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Lists the side panel shows as dropdowns.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LookupKind {
    Tags,
    Forms,
    Calendars,
    Pipelines,
    Stages,
    Users,
    Groups,
    Links,
    Fields,
    DateFields,
    EmailTemplates,
    Agents,
    IncentiveCampaigns,
}

impl LookupKind {
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_value(Value::String(s.to_string())).ok()
    }
}

/// CoreSwift's own CRM. Implement this against CoreSwift's existing services.
#[async_trait]
pub trait CrmHost: Send + Sync {
    async fn contact(&self, tenant: &str, contact_id: &str) -> HostResult<Option<Contact>>;
    async fn add_tag(&self, tenant: &str, contact_id: &str, tag: &str) -> HostResult<()>;
    async fn remove_tag(&self, tenant: &str, contact_id: &str, tag: &str) -> HostResult<()>;
    async fn set_field(&self, tenant: &str, contact_id: &str, field: &str, value: &str) -> HostResult<()>;
    async fn move_deal_stage(&self, tenant: &str, contact_id: &str, pipeline_id: &str, stage_id: &str) -> HostResult<()>;
    async fn create_task(&self, tenant: &str, req: TaskRequest) -> HostResult<String>;
    /// Returns the owner's user id. `group_id` set = round robin within that group.
    async fn assign_owner(&self, tenant: &str, contact_id: &str, user_id: Option<&str>, group_id: Option<&str>) -> HostResult<String>;
    async fn notify(&self, tenant: &str, user_ids: &[String], contact_id: &str, message: &str) -> HostResult<()>;
    /// Email goes through CoreSwift's mailer. Returns the message id.
    async fn send_email(&self, tenant: &str, req: EmailRequest) -> HostResult<String>;
    /// CoreSwift's message cap and opt-out rules.
    async fn message_cap(&self, tenant: &str, contact_id: &str, channel: Channel, marketing: bool) -> HostResult<CapDecision>;
    /// Public booking link of a CoreSwift calendar.
    async fn calendar_link(&self, tenant: &str, calendar_id: &str) -> HostResult<Option<String>>;
    /// Contacts whose `field` date equals `date` (or the same month and day when `yearly`).
    async fn contacts_with_date(&self, tenant: &str, field: &str, date: NaiveDate, yearly: bool) -> HostResult<Vec<String>>;
    async fn lookup(&self, tenant: &str, kind: LookupKind, parent: Option<&str>) -> HostResult<Vec<LookupItem>>;
    /// True while an unreleased contact import holds this contact or a tag it carries: no
    /// AUTOMATIC flow start (an event or a date) may enrol them until the user releases the hold.
    /// Manual "add these contacts" is a person's explicit act and is not blocked here.
    async fn contact_on_hold(&self, _tenant: &str, _contact_id: &str) -> bool {
        false
    }
    /// IANA time zone of the business. None = UTC.
    async fn tenant_timezone(&self, tenant: &str) -> HostResult<Option<String>>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RespondrRequest {
    pub contact_id: String,
    pub phone: Option<String>,
    pub channel: String,
    pub message: String,
    pub marketing: bool,
    pub idempotency_key: String,
}

/// MissedCall Respondr sends texts and makes calls (and keeps its own opt-out and quiet hours).
#[async_trait]
pub trait RespondrBridge: Send + Sync {
    async fn hand_off(&self, tenant: &str, req: RespondrRequest) -> HostResult<String>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRequest {
    pub contact_id: String,
    pub agent_id: String,
    pub instructions: String,
    /// Trigger payload and variables, so the agent knows what happened.
    pub context: Value,
    pub idempotency_key: String,
}

#[async_trait]
pub trait AgentBridge: Send + Sync {
    async fn hand_off(&self, tenant: &str, req: AgentRequest) -> HostResult<String>;
    async fn agents(&self, tenant: &str) -> HostResult<Vec<LookupItem>>;
}

#[async_trait]
pub trait IncentiveBridge: Send + Sync {
    /// This contact's link for a campaign.
    async fn campaign_link(&self, tenant: &str, campaign_id: &str, contact_id: &str) -> HostResult<String>;
    /// Campaign names for the dropdown, from the connected IncentiveSwift account.
    async fn campaigns(&self, tenant: &str) -> HostResult<Vec<LookupItem>>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookRequest {
    pub url: String,
    pub method: String,
    pub body: String,
    pub idempotency_key: String,
}

/// Plug in CoreSwift's HTTP client. It should refuse private and loopback
/// addresses after DNS resolution (the validator only checks the URL text).
#[async_trait]
pub trait WebhookClient: Send + Sync {
    async fn call(&self, tenant: &str, req: WebhookRequest) -> HostResult<u16>;
}

pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

pub struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// Bridges that aren't connected answer with a clear error, so a flow that uses
/// them fails that step with a readable reason instead of crashing.
pub struct NotConnected;

#[async_trait]
impl RespondrBridge for NotConnected {
    async fn hand_off(&self, _: &str, _: RespondrRequest) -> HostResult<String> {
        Err(HostError::not_connected("MissedCall Respondr"))
    }
}
#[async_trait]
impl AgentBridge for NotConnected {
    async fn hand_off(&self, _: &str, _: AgentRequest) -> HostResult<String> {
        Err(HostError::not_connected("Agent Hub"))
    }
    async fn agents(&self, _: &str) -> HostResult<Vec<LookupItem>> {
        Ok(vec![])
    }
}
#[async_trait]
impl IncentiveBridge for NotConnected {
    async fn campaign_link(&self, _: &str, _: &str, _: &str) -> HostResult<String> {
        Err(HostError::not_connected("IncentiveSwift"))
    }
    async fn campaigns(&self, _: &str) -> HostResult<Vec<LookupItem>> {
        Ok(vec![])
    }
}
#[async_trait]
impl WebhookClient for NotConnected {
    async fn call(&self, _: &str, _: WebhookRequest) -> HostResult<u16> {
        Err(HostError::not_connected("Webhooks"))
    }
}

/// Everything the executor can touch, bundled.
#[derive(Clone)]
pub struct Integrations {
    pub crm: Arc<dyn CrmHost>,
    pub respondr: Arc<dyn RespondrBridge>,
    pub agents: Arc<dyn AgentBridge>,
    pub incentives: Arc<dyn IncentiveBridge>,
    pub webhooks: Arc<dyn WebhookClient>,
    pub ai: Arc<dyn crate::ai::AiAssistant>,
    pub clock: Arc<dyn Clock>,
}

impl Integrations {
    /// Starts with only the CRM; every bridge answers "not connected" and AI is off.
    pub fn new(crm: Arc<dyn CrmHost>) -> Self {
        Self {
            crm,
            respondr: Arc::new(NotConnected),
            agents: Arc::new(NotConnected),
            incentives: Arc::new(NotConnected),
            webhooks: Arc::new(NotConnected),
            ai: Arc::new(crate::ai::NoAi),
            clock: Arc::new(SystemClock),
        }
    }
    pub fn with_respondr(mut self, r: Arc<dyn RespondrBridge>) -> Self {
        self.respondr = r;
        self
    }
    pub fn with_agents(mut self, a: Arc<dyn AgentBridge>) -> Self {
        self.agents = a;
        self
    }
    pub fn with_incentives(mut self, i: Arc<dyn IncentiveBridge>) -> Self {
        self.incentives = i;
        self
    }
    pub fn with_webhooks(mut self, w: Arc<dyn WebhookClient>) -> Self {
        self.webhooks = w;
        self
    }
    pub fn with_ai(mut self, ai: Arc<dyn crate::ai::AiAssistant>) -> Self {
        self.ai = ai;
        self
    }
    pub fn with_clock(mut self, c: Arc<dyn Clock>) -> Self {
        self.clock = c;
        self
    }

    pub async fn lookup(&self, tenant: &str, kind: LookupKind, parent: Option<&str>) -> HostResult<Vec<LookupItem>> {
        match kind {
            LookupKind::Agents => self.agents.agents(tenant).await,
            LookupKind::IncentiveCampaigns => self.incentives.campaigns(tenant).await,
            _ => self.crm.lookup(tenant, kind, parent).await,
        }
    }
}
