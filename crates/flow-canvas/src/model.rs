//! Flow model: the graph a user draws on the canvas, its published versions,
//! and the runtime records (enrollments and step log) the executor writes.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::nodes::NodeKind;

/// Canvas coordinates of a block (top-left corner, in canvas units).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

/// One block on the canvas.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Node {
    /// Stable id inside the flow, e.g. "n1". Chosen by the canvas.
    pub id: String,
    /// Optional name the user gives the block. Falls back to the block type label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub position: Position,
    /// Free note shown under the block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// What the block does, with its settings. Serialized as `{"type": "...", ...}`.
    pub config: NodeKind,
}

/// A line from one block's output port to another block.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Edge {
    pub id: String,
    pub from: String,
    /// Output port on `from`: "next" for plain blocks, "yes"/"no" for if/else,
    /// or the port names of answer, meaning and split branches.
    #[serde(default = "default_port")]
    pub port: String,
    pub to: String,
}

pub fn default_port() -> String {
    "next".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Graph {
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
}

impl Graph {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }
    pub fn edge_from(&self, from: &str, port: &str) -> Option<&Edge> {
        self.edges.iter().find(|e| e.from == from && e.port == port)
    }
    pub fn outgoing<'a>(&'a self, from: &'a str) -> impl Iterator<Item = &'a Edge> + 'a {
        self.edges.iter().filter(move |e| e.from == from)
    }
    pub fn incoming<'a>(&'a self, to: &'a str) -> impl Iterator<Item = &'a Edge> + 'a {
        self.edges.iter().filter(move |e| e.to == to)
    }
    pub fn triggers(&self) -> impl Iterator<Item = &Node> {
        self.nodes.iter().filter(|n| n.config.is_trigger())
    }
    /// Distinct trigger type names in this graph, used to index published flows.
    pub fn trigger_types(&self) -> Vec<String> {
        let mut v: Vec<String> = self.triggers().map(|n| n.config.type_name().to_string()).collect();
        v.sort();
        v.dedup();
        v
    }
    /// Lays blocks out top to bottom by depth when every block sits at 0,0
    /// (imports and templates). Leaves hand-placed graphs alone.
    pub fn auto_layout_if_unplaced(&mut self) {
        if self.nodes.iter().any(|n| n.position != Position::default()) {
            return;
        }
        self.auto_layout();
    }
    pub fn auto_layout(&mut self) {
        let mut depth: BTreeMap<String, usize> = BTreeMap::new();
        let mut queue: std::collections::VecDeque<String> = self.triggers().map(|n| n.id.clone()).collect();
        for id in &queue {
            depth.insert(id.clone(), 0);
        }
        let mut guard = 0;
        while let Some(id) = queue.pop_front() {
            guard += 1;
            if guard > 10_000 {
                break;
            }
            let d = depth[&id];
            for e in self.edges.iter().filter(|e| e.from == id) {
                if !depth.contains_key(&e.to) {
                    depth.insert(e.to.clone(), d + 1);
                    queue.push_back(e.to.clone());
                }
            }
        }
        let max = depth.values().copied().max().unwrap_or(0);
        let mut per_row: BTreeMap<usize, usize> = BTreeMap::new();
        for n in self.nodes.iter_mut() {
            let d = *depth.get(&n.id).unwrap_or(&(max + 1));
            let col = per_row.entry(d).or_insert(0);
            n.position = Position { x: 80.0 + (*col as f64) * 300.0, y: 60.0 + (d as f64) * 150.0 };
            *col += 1;
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FlowStatus {
    /// Never published. Cannot run.
    Draft,
    /// Has at least one published version. Runs only while `enabled` is true.
    Published,
    /// Deleted by the user. Kept for history; never runs.
    Archived,
}

impl FlowStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            FlowStatus::Draft => "draft",
            FlowStatus::Published => "published",
            FlowStatus::Archived => "archived",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "published" => FlowStatus::Published,
            "archived" => FlowStatus::Archived,
            _ => FlowStatus::Draft,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnError {
    /// Stop this contact's run and mark it failed (default).
    #[default]
    Stop,
    /// Log the failure and carry on to the next block.
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FlowSettings {
    /// Let a contact go through this automation again after an earlier run ended.
    #[serde(default)]
    pub allow_reentry: bool,
    /// With re-entry on, the least time between two starts for one contact.
    #[serde(default)]
    pub reentry_cooldown_hours: Option<u32>,
    /// A contact who gets any of these tags leaves the automation at its next step.
    #[serde(default)]
    pub exit_on_tags: Vec<String>,
    #[serde(default)]
    pub on_error: OnError,
}

impl Default for FlowSettings {
    fn default() -> Self {
        Self { allow_reentry: false, reentry_cooldown_hours: None, exit_on_tags: vec![], on_error: OnError::Stop }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Flow {
    pub id: Uuid,
    pub tenant_id: String,
    pub name: String,
    /// The automation type picked from the dropdown: reminder, follow_up,
    /// after_sale, nurture, re_engagement, alert, celebration, lead_capture, custom.
    pub automation_type: String,
    #[serde(default)]
    pub description: String,
    pub status: FlowStatus,
    /// Runs only when true AND status is published. New flows are always false.
    pub enabled: bool,
    /// The graph being edited. Publishing copies it into a new version.
    pub draft: Graph,
    pub settings: FlowSettings,
    /// Bumped on every save; a save with an older revision is refused (two tabs).
    pub revision: i64,
    pub published_version: Option<i32>,
    /// Set when this flow was imported from an older rule-based automation.
    pub legacy_rule_id: Option<String>,
    pub template_key: Option<String>,
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Flow {
    pub fn new(tenant_id: &str, name: &str, automation_type: &str, created_by: Option<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            tenant_id: tenant_id.to_string(),
            name: name.to_string(),
            automation_type: automation_type.to_string(),
            description: String::new(),
            status: FlowStatus::Draft,
            enabled: false,
            draft: Graph::default(),
            settings: FlowSettings::default(),
            revision: 1,
            published_version: None,
            legacy_rule_id: None,
            template_key: None,
            created_by,
            created_at: now,
            updated_at: now,
        }
    }
    pub fn is_live(&self) -> bool {
        self.enabled && self.status == FlowStatus::Published && self.published_version.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FlowVersion {
    pub flow_id: Uuid,
    pub tenant_id: String,
    pub version: i32,
    pub graph: Graph,
    pub settings: FlowSettings,
    pub published_by: Option<String>,
    pub published_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentStatus {
    Active,
    Waiting,
    Completed,
    Exited,
    Failed,
}

impl EnrollmentStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            EnrollmentStatus::Active => "active",
            EnrollmentStatus::Waiting => "waiting",
            EnrollmentStatus::Completed => "completed",
            EnrollmentStatus::Exited => "exited",
            EnrollmentStatus::Failed => "failed",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "active" => Self::Active,
            "waiting" => Self::Waiting,
            "completed" => Self::Completed,
            "exited" => Self::Exited,
            _ => Self::Failed,
        }
    }
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Active | Self::Waiting)
    }
}

/// One contact's run through one version of a flow.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Enrollment {
    pub id: Uuid,
    pub tenant_id: String,
    pub flow_id: Uuid,
    pub version: i32,
    pub contact_id: String,
    pub status: EnrollmentStatus,
    /// Block to run next. None once finished.
    pub cursor: Option<String>,
    /// How many times the contact has entered `cursor` (part of the idempotency key).
    pub cursor_visit: u32,
    pub visits: BTreeMap<String, u32>,
    /// `{"event": {...trigger payload...}, "vars": {...values set by blocks...}}`
    pub context: Value,
    pub wake_at: Option<DateTime<Utc>>,
    /// Retries used on the current block.
    pub attempts: u32,
    pub last_error: Option<String>,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl Enrollment {
    pub fn new(tenant_id: &str, flow_id: Uuid, version: i32, contact_id: &str, start_node: &str, event: Value, now: DateTime<Utc>) -> Self {
        let mut visits = BTreeMap::new();
        visits.insert(start_node.to_string(), 1);
        Self {
            id: Uuid::new_v4(),
            tenant_id: tenant_id.to_string(),
            flow_id,
            version,
            contact_id: contact_id.to_string(),
            status: EnrollmentStatus::Waiting,
            cursor: Some(start_node.to_string()),
            cursor_visit: 1,
            visits,
            context: json!({ "event": event, "vars": {} }),
            wake_at: Some(now),
            attempts: 0,
            last_error: None,
            started_at: now,
            updated_at: now,
            finished_at: None,
        }
    }
    pub fn var(&self, key: &str) -> Option<&Value> {
        self.context.get("vars").and_then(|v| v.get(key))
    }
    pub fn set_var(&mut self, key: &str, value: Value) {
        if !self.context.is_object() {
            self.context = json!({ "event": {}, "vars": {} });
        }
        let obj = self.context.as_object_mut().expect("object");
        let vars = obj.entry("vars").or_insert_with(|| json!({}));
        if !vars.is_object() {
            *vars = json!({});
        }
        vars.as_object_mut().expect("object").insert(key.to_string(), value);
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StepOutcome {
    /// Claimed, action not confirmed yet (a crash here means the step is retried
    /// with the same idempotency key).
    Running,
    Ok,
    Skipped,
    /// Held back by the message cap or a time window; runs again later.
    Deferred,
    Failed,
}

impl StepOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            StepOutcome::Running => "running",
            StepOutcome::Ok => "ok",
            StepOutcome::Skipped => "skipped",
            StepOutcome::Deferred => "deferred",
            StepOutcome::Failed => "failed",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "running" => Self::Running,
            "ok" => Self::Ok,
            "skipped" => Self::Skipped,
            "deferred" => Self::Deferred,
            _ => Self::Failed,
        }
    }
}

/// Audit log row: one block run for one contact.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StepRecord {
    pub idempotency_key: String,
    pub tenant_id: String,
    pub enrollment_id: Uuid,
    pub flow_id: Uuid,
    pub node_id: String,
    pub node_type: String,
    pub outcome: StepOutcome,
    /// Port taken out of the block. None means the run ends here.
    pub port: Option<String>,
    pub wait_until: Option<DateTime<Utc>>,
    /// What happened, in plain words plus data (`summary`, `set_vars`, ids).
    pub detail: Value,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// Answers a business has already given during template setup, so later
/// templates only ask what's new.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BrandProfile {
    /// Brand-wide answers: brand_name, tone, never_say, sender_name, business_type...
    #[serde(default)]
    pub answers: BTreeMap<String, Value>,
    /// Last answers to per-automation questions (redirect link, calendar), used to prefill.
    #[serde(default)]
    pub recent: BTreeMap<String, Value>,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
}
