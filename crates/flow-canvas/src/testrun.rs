//! Test runs: walk a sample (or real) contact through a graph without sending
//! anything or changing any record. Reads (the contact, calendar links,
//! dropdown lists, the AI branch) use the real services; every write is only
//! recorded. Waits are skipped forward on a pretend clock.

use async_trait::async_trait;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::ai::{AiAssistant, SetupRequest, SetupSuggestion};
use crate::engine::{Engine, EngineConfig};
use crate::host::*;
use crate::model::*;
use crate::nodes::{MeaningLabel, NodeKind, SplitBranch};
use crate::store::{FlowStore, MemoryStore};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TestRunRequest {
    /// A real contact to read (read only). Leave empty to use `sample`.
    #[serde(default)]
    pub contact_id: Option<String>,
    #[serde(default)]
    pub sample: Option<Contact>,
    /// Trigger data, e.g. {"answers": {"message": "How much is it?"}} or {"starts_at": "..."}.
    #[serde(default)]
    pub event: Option<Value>,
    /// Force a branch: block id -> port.
    #[serde(default)]
    pub forced_ports: BTreeMap<String, String>,
    /// Which start block to begin at (default: the first one).
    #[serde(default)]
    pub start_node: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxAction {
    pub kind: String,
    pub summary: String,
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceStep {
    pub node_id: String,
    pub node_type: String,
    pub outcome: StepOutcome,
    pub port: Option<String>,
    pub summary: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestRunReport {
    pub status: EnrollmentStatus,
    pub last_error: Option<String>,
    pub steps: Vec<TraceStep>,
    /// What would have happened for real.
    pub actions: Vec<SandboxAction>,
    pub notes: Vec<String>,
}

type Log = Arc<Mutex<Vec<SandboxAction>>>;

fn log(l: &Log, kind: &str, summary: String, data: Value) {
    l.lock().unwrap_or_else(|e| e.into_inner()).push(SandboxAction { kind: kind.into(), summary, data });
}

struct SandboxClock(Mutex<DateTime<Utc>>);
impl Clock for SandboxClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct SandboxCrm {
    real: Arc<dyn CrmHost>,
    contact: Mutex<Contact>,
    log: Log,
}

impl SandboxCrm {
    fn edit(&self, f: impl FnOnce(&mut Contact)) {
        f(&mut self.contact.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

#[async_trait]
impl CrmHost for SandboxCrm {
    async fn contact(&self, _: &str, _: &str) -> HostResult<Option<Contact>> {
        Ok(Some(self.contact.lock().unwrap_or_else(|e| e.into_inner()).clone()))
    }
    async fn add_tag(&self, _: &str, _: &str, tag: &str) -> HostResult<()> {
        self.edit(|c| {
            if !c.has_tag(tag) {
                c.tags.push(tag.into())
            }
        });
        log(&self.log, "add_tag", format!("Would add tag \"{tag}\""), json!({ "tag": tag }));
        Ok(())
    }
    async fn remove_tag(&self, _: &str, _: &str, tag: &str) -> HostResult<()> {
        self.edit(|c| c.tags.retain(|t| !t.eq_ignore_ascii_case(tag)));
        log(&self.log, "remove_tag", format!("Would remove tag \"{tag}\""), json!({ "tag": tag }));
        Ok(())
    }
    async fn set_field(&self, _: &str, _: &str, field: &str, value: &str) -> HostResult<()> {
        self.edit(|c| {
            c.fields.insert(field.into(), Value::String(value.into()));
        });
        log(&self.log, "update_field", format!("Would set {field} to \"{value}\""), json!({ "field": field, "value": value }));
        Ok(())
    }
    async fn move_deal_stage(&self, _: &str, _: &str, pipeline_id: &str, stage_id: &str) -> HostResult<()> {
        log(&self.log, "move_deal_stage", "Would move the deal".into(), json!({ "pipeline_id": pipeline_id, "stage_id": stage_id }));
        Ok(())
    }
    async fn create_task(&self, _: &str, req: TaskRequest) -> HostResult<String> {
        log(&self.log, "create_task", format!("Would create task \"{}\"", req.title), serde_json::to_value(&req).unwrap_or_default());
        Ok("test-task".into())
    }
    async fn assign_owner(&self, _: &str, _: &str, user_id: Option<&str>, group_id: Option<&str>) -> HostResult<String> {
        let owner = user_id.map(String::from).unwrap_or_else(|| "next person in the group".into());
        self.edit(|c| c.owner_id = Some(owner.clone()));
        log(&self.log, "assign_owner", format!("Would assign {owner}"), json!({ "user_id": user_id, "group_id": group_id }));
        Ok(owner)
    }
    async fn notify(&self, _: &str, user_ids: &[String], _: &str, message: &str) -> HostResult<()> {
        log(&self.log, "notify_team", format!("Would alert {} people: {message}", user_ids.len()), json!({ "user_ids": user_ids, "message": message }));
        Ok(())
    }
    async fn send_email(&self, _: &str, req: EmailRequest) -> HostResult<String> {
        log(&self.log, "send_email", format!("Would email \"{}\"", req.subject), json!({ "subject": req.subject, "body": req.body, "marketing": req.marketing }));
        Ok("test-email".into())
    }
    async fn message_cap(&self, _: &str, _: &str, _: Channel, _: bool) -> HostResult<CapDecision> {
        Ok(CapDecision::Allow)
    }
    async fn calendar_link(&self, tenant: &str, calendar_id: &str) -> HostResult<Option<String>> {
        Ok(self.real.calendar_link(tenant, calendar_id).await.ok().flatten().or_else(|| Some(format!("https://example.invalid/book/{calendar_id}"))))
    }
    async fn contacts_with_date(&self, _: &str, _: &str, _: NaiveDate, _: bool) -> HostResult<Vec<String>> {
        Ok(vec![])
    }
    async fn lookup(&self, tenant: &str, kind: LookupKind, parent: Option<&str>) -> HostResult<Vec<LookupItem>> {
        self.real.lookup(tenant, kind, parent).await
    }
    async fn tenant_timezone(&self, tenant: &str) -> HostResult<Option<String>> {
        self.real.tenant_timezone(tenant).await
    }
}

struct SandboxBridges {
    log: Log,
}

#[async_trait]
impl RespondrBridge for SandboxBridges {
    async fn hand_off(&self, _: &str, req: RespondrRequest) -> HostResult<String> {
        log(&self.log, "respondr_message", format!("Would hand a {} to MissedCall Respondr: {}", req.channel, req.message), json!({ "channel": req.channel, "message": req.message }));
        Ok("test".into())
    }
}
#[async_trait]
impl AgentBridge for SandboxBridges {
    async fn hand_off(&self, _: &str, req: AgentRequest) -> HostResult<String> {
        log(&self.log, "agent_handoff", format!("Would hand to agent {}", req.agent_id), json!({ "agent_id": req.agent_id, "instructions": req.instructions }));
        Ok("test".into())
    }
    async fn agents(&self, _: &str) -> HostResult<Vec<LookupItem>> {
        Ok(vec![])
    }
}
#[async_trait]
impl IncentiveBridge for SandboxBridges {
    async fn campaign_link(&self, _: &str, campaign_id: &str, _: &str) -> HostResult<String> {
        log(&self.log, "incentive_link", format!("Would get the link for campaign {campaign_id}"), json!({ "campaign_id": campaign_id }));
        Ok(format!("https://example.invalid/incentive/{campaign_id}"))
    }
    async fn campaigns(&self, _: &str) -> HostResult<Vec<LookupItem>> {
        Ok(vec![])
    }
}
#[async_trait]
impl WebhookClient for SandboxBridges {
    async fn call(&self, _: &str, req: WebhookRequest) -> HostResult<u16> {
        log(&self.log, "webhook", format!("Would {} {}", req.method, req.url), json!({ "url": req.url, "body": req.body }));
        Ok(200)
    }
}

/// Uses the real AI for meaning branches (it only reads), unless a branch is forced.
struct SandboxAi(Arc<dyn AiAssistant>);
#[async_trait]
impl AiAssistant for SandboxAi {
    async fn classify(&self, tenant: &str, text: &str, question: &str, labels: &[MeaningLabel]) -> HostResult<Option<String>> {
        self.0.classify(tenant, text, question, labels).await
    }
    async fn setup_suggest(&self, _: SetupRequest) -> HostResult<SetupSuggestion> {
        Ok(SetupSuggestion::default())
    }
}

/// Sample trigger data so waits and answers have something to read.
pub fn sample_event(kind: &NodeKind, now: DateTime<Utc>) -> Value {
    match kind {
        NodeKind::Booking { calendar_id, event } => json!({ "type": "booking", "calendar_id": calendar_id, "event": event, "starts_at": (now + Duration::days(3)).to_rfc3339() }),
        NodeKind::FormSubmitted { form_id } => json!({ "type": "form_submitted", "form_id": form_id, "answers": { "message": "Hi, how much would this cost and can I book this week?" } }),
        other => json!({ "type": other.type_name() }),
    }
}

fn sample_contact() -> Contact {
    Contact {
        id: "test-contact".into(),
        first_name: Some("Sam".into()),
        last_name: Some("Sample".into()),
        email: Some("sam@example.invalid".into()),
        phone: Some("+15555550100".into()),
        score: Some(72.0),
        score_band: Some("hot".into()),
        ..Default::default()
    }
}

pub async fn test_run(real: &Integrations, tenant: &str, graph: &Graph, settings: &FlowSettings, req: TestRunRequest) -> Result<TestRunReport, String> {
    let mut notes = vec![];
    let contact = match req.contact_id.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(id) => real.crm.contact(tenant, id).await.map_err(|e| e.message)?.ok_or("That contact wasn't found.")?,
        None => req.sample.clone().unwrap_or_else(sample_contact),
    };
    let start = match &req.start_node {
        Some(id) => graph.node(id).filter(|n| n.config.is_trigger()).ok_or("That start block wasn't found.")?,
        None => graph.triggers().next().ok_or("Add a start block first.")?,
    };

    // Forced branches: swap the block for a one-way split so it always takes that port.
    let mut g = graph.clone();
    for (node_id, port) in &req.forced_ports {
        if let Some(n) = g.nodes.iter_mut().find(|n| &n.id == node_id) {
            if n.config.ports().contains(port) && n.config.ports().len() > 1 {
                n.config = NodeKind::RandomSplit { branches: vec![SplitBranch { port: port.clone(), label: String::new(), weight: 1 }] };
                notes.push(format!("Forced {node_id} to take \"{port}\"."));
            }
        }
    }

    let clock = Arc::new(SandboxClock(Mutex::new(real.clock.now())));
    let actions: Log = Arc::new(Mutex::new(vec![]));
    let bridges = Arc::new(SandboxBridges { log: actions.clone() });
    let int = Integrations {
        crm: Arc::new(SandboxCrm { real: real.crm.clone(), contact: Mutex::new(contact.clone()), log: actions.clone() }),
        respondr: bridges.clone(),
        agents: bridges.clone(),
        incentives: bridges.clone(),
        webhooks: bridges,
        ai: Arc::new(SandboxAi(real.ai.clone())),
        clock: clock.clone(),
    };
    let store = Arc::new(MemoryStore::new());
    let mut flow = Flow::new(tenant, "test run", "custom", None);
    flow.status = FlowStatus::Published;
    flow.enabled = true;
    flow.published_version = Some(1);
    flow.draft = g.clone();
    store.insert_flow(&flow).await.map_err(|e| e.to_string())?;
    store
        .insert_version(&FlowVersion { flow_id: flow.id, tenant_id: tenant.into(), version: 1, graph: g, settings: settings.clone(), published_by: None, published_at: clock.now() })
        .await
        .map_err(|e| e.to_string())?;

    let event = req.event.clone().map(|e| {
        let mut base = sample_event(&start.config, clock.now());
        if let (Some(b), Some(o)) = (base.as_object_mut(), e.as_object()) {
            for (k, v) in o {
                b.insert(k.clone(), v.clone());
            }
        }
        base
    });
    let event = event.unwrap_or_else(|| sample_event(&start.config, clock.now()));
    let e = Enrollment::new(tenant, flow.id, 1, &contact.id, &start.id, event, clock.now());
    store.insert_enrollment(&e).await.map_err(|e| e.to_string())?;

    let engine = Engine::new(store.clone(), int, EngineConfig { max_retries: 0, ..Default::default() });
    let mut status = EnrollmentStatus::Waiting;
    let mut last_error = None;
    for _ in 0..80 {
        let after = engine.advance(e.id).await.map_err(|e| e.to_string())?;
        status = after.status;
        last_error = after.last_error.clone();
        match (after.status, after.wake_at) {
            (EnrollmentStatus::Waiting, Some(w)) => {
                let now = clock.now();
                if w > now {
                    let gap = w - now;
                    notes.push(format!("Skipped ahead {} (a wait).", human(gap)));
                    *clock.0.lock().unwrap_or_else(|e| e.into_inner()) = w;
                }
            }
            (EnrollmentStatus::Waiting, None) | (EnrollmentStatus::Active, _) => {}
            _ => break,
        }
    }
    let steps = store
        .steps_for_enrollment(tenant, e.id)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|s| TraceStep {
            node_id: s.node_id,
            node_type: s.node_type,
            outcome: s.outcome,
            port: s.port,
            summary: s.detail.get("summary").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            at: s.started_at,
        })
        .collect();
    let actions = actions.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Ok(TestRunReport { status, last_error, steps, actions, notes })
}

fn human(d: Duration) -> String {
    let m = d.num_minutes();
    if m < 120 {
        format!("{m} minutes")
    } else if m < 48 * 60 {
        format!("{} hours", m / 60)
    } else {
        format!("{} days", m / 1440)
    }
}
