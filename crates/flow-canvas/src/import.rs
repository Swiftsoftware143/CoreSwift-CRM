//! Moves CoreSwift's existing rule-based automations onto the canvas so they
//! keep running. Map each existing rule row into a `LegacyRule` (trigger,
//! conditions, actions with delays) and call `import_rules`.
//!
//! A rule that was switched on stays on after import (it was already in use),
//! unless `ImportOptions::keep_active` is false. Turn the old rule off in the
//! same transaction, using `ImportResult::rule_id`, so nothing runs twice.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::*;
use crate::nodes::{Condition, MatchMode, NodeKind, TimeUnit};
use crate::ops;
use crate::store::FlowStore;
use crate::validate::Issue;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyStep {
    /// Wait this long before the action (0 = right away).
    #[serde(default)]
    pub delay_minutes: u32,
    /// Any action block, e.g. {"type": "send_email", ...} or {"type": "add_tag", "tag": "x"}.
    pub action: NodeKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyRule {
    /// The old rule's id, kept on the flow as `legacy_rule_id`.
    pub id: String,
    pub name: String,
    pub active: bool,
    #[serde(default)]
    pub automation_type: Option<String>,
    /// A start block, e.g. {"type": "tag_added", "tag": "new lead"}.
    pub trigger: NodeKind,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    #[serde(default = "yes")]
    pub match_all: bool,
    pub actions: Vec<LegacyStep>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportOptions {
    pub keep_active: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self { keep_active: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportResult {
    pub rule_id: String,
    pub flow_id: Option<Uuid>,
    /// published = runs from the canvas now; draft = needs fixing first (old rule keeps running).
    pub state: String,
    pub enabled: bool,
    pub already_imported: bool,
    pub issues: Vec<Issue>,
}

fn delay_node(id: &str, minutes: u32) -> Node {
    let (amount, unit) = if minutes % 1440 == 0 { (minutes / 1440, TimeUnit::Days) } else if minutes % 60 == 0 { (minutes / 60, TimeUnit::Hours) } else { (minutes, TimeUnit::Minutes) };
    Node { id: id.into(), label: None, position: Position::default(), note: None, config: NodeKind::Wait { amount, unit } }
}

/// Turns a rule into a straight-line graph: start -> (if/else) -> [wait -> action]...
pub fn rule_to_graph(rule: &LegacyRule) -> Graph {
    let mut g = Graph::default();
    let mut edge = 0;
    let mut link = |g: &mut Graph, from: &str, port: &str, to: &str| {
        edge += 1;
        g.edges.push(Edge { id: format!("e{edge}"), from: from.into(), port: port.into(), to: to.into() });
    };
    g.nodes.push(Node { id: "t1".into(), label: Some(rule.name.clone()), position: Position::default(), note: None, config: rule.trigger.clone() });
    let mut prev = ("t1".to_string(), "next".to_string());
    if !rule.conditions.is_empty() {
        g.nodes.push(Node {
            id: "c1".into(),
            label: Some("Rule conditions".into()),
            position: Position::default(),
            note: None,
            config: NodeKind::IfElse { mode: if rule.match_all { MatchMode::All } else { MatchMode::Any }, conditions: rule.conditions.clone() },
        });
        g.nodes.push(Node { id: "x1".into(), label: Some("Conditions not met".into()), position: Position::default(), note: None, config: NodeKind::End { reason: Some("conditions not met".into()) } });
        link(&mut g, "t1", "next", "c1");
        link(&mut g, "c1", "no", "x1");
        prev = ("c1".into(), "yes".into());
    }
    for (i, step) in rule.actions.iter().enumerate() {
        if step.delay_minutes > 0 {
            let wid = format!("w{}", i + 1);
            g.nodes.push(delay_node(&wid, step.delay_minutes));
            link(&mut g, &prev.0, &prev.1, &wid);
            prev = (wid, "next".into());
        }
        let aid = format!("a{}", i + 1);
        g.nodes.push(Node { id: aid.clone(), label: None, position: Position::default(), note: None, config: step.action.clone() });
        link(&mut g, &prev.0, &prev.1, &aid);
        prev = (aid, "next".into());
    }
    g.auto_layout();
    g
}

pub async fn import_rules(store: &dyn FlowStore, tenant: &str, rules: &[LegacyRule], opts: &ImportOptions, user: Option<String>) -> Result<Vec<ImportResult>, ops::OpError> {
    let existing = store.list_flows(tenant).await?;
    let mut out = vec![];
    for rule in rules {
        if let Some(f) = existing.iter().find(|f| f.legacy_rule_id.as_deref() == Some(rule.id.as_str())) {
            out.push(ImportResult { rule_id: rule.id.clone(), flow_id: Some(f.id), state: f.status.as_str().into(), enabled: f.enabled, already_imported: true, issues: vec![] });
            continue;
        }
        let mut flow = Flow::new(tenant, &rule.name, rule.automation_type.as_deref().unwrap_or("custom"), user.clone());
        flow.description = "Moved from the older rule list.".into();
        flow.legacy_rule_id = Some(rule.id.clone());
        flow.draft = rule_to_graph(rule);
        store.insert_flow(&flow).await?;
        match ops::publish(store, tenant, flow.id, user.clone()).await {
            Ok((published, report)) => {
                let on = rule.active && opts.keep_active;
                let f = if on { ops::set_enabled(store, tenant, published.id, true).await? } else { published };
                out.push(ImportResult { rule_id: rule.id.clone(), flow_id: Some(f.id), state: "published".into(), enabled: f.enabled, already_imported: false, issues: report.issues });
            }
            Err(ops::OpError::Invalid(report)) => {
                out.push(ImportResult { rule_id: rule.id.clone(), flow_id: Some(flow.id), state: "draft".into(), enabled: false, already_imported: false, issues: report.issues });
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}
