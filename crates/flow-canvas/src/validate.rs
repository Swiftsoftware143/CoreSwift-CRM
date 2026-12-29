//! Checks a graph before it can be published. Errors block publishing;
//! warnings are shown on the blocks but don't block.

use chrono::NaiveTime;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::model::{Graph, Node};
use crate::nodes::{AssignMode, Condition, NodeKind};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Issue {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub ok: bool,
    pub issues: Vec<Issue>,
}

impl Report {
    pub fn errors(&self) -> impl Iterator<Item = &Issue> {
        self.issues.iter().filter(|i| i.severity == Severity::Error)
    }
}

pub struct ValidateOptions<'a> {
    pub max_nodes: usize,
    /// Phrases the brand never wants to say (from the brand profile).
    pub never_say: &'a [String],
}

impl Default for ValidateOptions<'_> {
    fn default() -> Self {
        Self { max_nodes: 250, never_say: &[] }
    }
}

struct Ctx {
    issues: Vec<Issue>,
}

impl Ctx {
    fn err(&mut self, node: Option<&str>, code: &str, msg: impl Into<String>) {
        self.issues.push(Issue { severity: Severity::Error, code: code.into(), message: msg.into(), node_id: node.map(String::from), edge_id: None });
    }
    fn warn(&mut self, node: Option<&str>, code: &str, msg: impl Into<String>) {
        self.issues.push(Issue { severity: Severity::Warning, code: code.into(), message: msg.into(), node_id: node.map(String::from), edge_id: None });
    }
    fn edge_err(&mut self, edge: &str, code: &str, msg: impl Into<String>) {
        self.issues.push(Issue { severity: Severity::Error, code: code.into(), message: msg.into(), node_id: None, edge_id: Some(edge.into()) });
    }
}

pub fn validate(graph: &Graph, opts: &ValidateOptions) -> Report {
    let mut c = Ctx { issues: vec![] };

    if graph.nodes.is_empty() {
        c.err(None, "empty", "Add a start block to begin.");
        return finish(c);
    }
    if graph.nodes.len() > opts.max_nodes {
        c.err(None, "too_big", format!("An automation can have up to {} blocks.", opts.max_nodes));
    }

    let mut ids = HashSet::new();
    for n in &graph.nodes {
        if n.id.trim().is_empty() || !ids.insert(n.id.as_str()) {
            c.err(Some(&n.id), "duplicate_id", "Two blocks share the same id.");
        }
    }

    if graph.triggers().next().is_none() {
        c.err(None, "no_trigger", "Add a start block (for example Tag added or Form submitted).");
    }

    // Edges
    let mut used_ports: HashSet<(&str, &str)> = HashSet::new();
    let mut edge_ids = HashSet::new();
    for e in &graph.edges {
        if !edge_ids.insert(e.id.as_str()) {
            c.edge_err(&e.id, "duplicate_edge_id", "Two lines share the same id.");
        }
        let Some(from) = graph.node(&e.from) else {
            c.edge_err(&e.id, "dangling_edge", "A line starts at a block that no longer exists.");
            continue;
        };
        let Some(to) = graph.node(&e.to) else {
            c.edge_err(&e.id, "dangling_edge", "A line points to a block that no longer exists.");
            continue;
        };
        if !from.config.ports().contains(&e.port) {
            c.edge_err(&e.id, "bad_port", format!("\"{}\" has no \"{}\" output. Reconnect this line.", display(from), e.port));
        }
        if to.config.is_trigger() {
            c.edge_err(&e.id, "into_trigger", "Lines can't go into a start block.");
        }
        if !used_ports.insert((e.from.as_str(), e.port.as_str())) {
            c.edge_err(&e.id, "port_twice", format!("The \"{}\" output of \"{}\" has two lines. Use a split block to branch.", e.port, display(from)));
        }
    }

    // Reachability from triggers
    let reachable = reachable(graph);
    for n in &graph.nodes {
        if !n.config.is_trigger() && !reachable.contains(n.id.as_str()) {
            c.warn(Some(&n.id), "unreachable", format!("\"{}\" isn't connected to a start block, so it never runs.", display(n)));
        }
    }

    // Loops must contain a wait
    for cycle in cycles(graph) {
        if !cycle.iter().any(|id| graph.node(id).map(|n| n.config.is_wait()).unwrap_or(false)) {
            let first = cycle.first().cloned();
            c.err(first.as_deref(), "loop_without_wait", "This loop has no Wait block, so it would repeat instantly. Add a Wait inside the loop.");
        }
    }

    for n in &graph.nodes {
        check_node(&mut c, graph, n, opts);
    }
    finish(c)
}

fn finish(c: Ctx) -> Report {
    let ok = !c.issues.iter().any(|i| i.severity == Severity::Error);
    Report { ok, issues: c.issues }
}

fn display(n: &Node) -> String {
    n.label.clone().unwrap_or_else(|| n.config.type_name().replace('_', " "))
}

fn reachable(graph: &Graph) -> HashSet<&str> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut stack: Vec<&str> = graph.triggers().map(|n| n.id.as_str()).collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        for e in graph.edges.iter().filter(|e| e.from == id) {
            stack.push(e.to.as_str());
        }
    }
    seen
}

/// Strongly connected components with more than one node, or a self loop (Tarjan).
fn cycles(graph: &Graph) -> Vec<Vec<String>> {
    let ids: Vec<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
    let index_of: BTreeMap<&str, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut adj = vec![vec![]; ids.len()];
    for e in &graph.edges {
        if let (Some(&a), Some(&b)) = (index_of.get(e.from.as_str()), index_of.get(e.to.as_str())) {
            adj[a].push(b);
        }
    }
    struct T<'a> {
        adj: &'a Vec<Vec<usize>>,
        index: Vec<Option<usize>>,
        low: Vec<usize>,
        on: Vec<bool>,
        stack: Vec<usize>,
        next: usize,
        out: Vec<Vec<usize>>,
    }
    fn strong(t: &mut T, v: usize) {
        t.index[v] = Some(t.next);
        t.low[v] = t.next;
        t.next += 1;
        t.stack.push(v);
        t.on[v] = true;
        for i in 0..t.adj[v].len() {
            let w = t.adj[v][i];
            if t.index[w].is_none() {
                strong(t, w);
                t.low[v] = t.low[v].min(t.low[w]);
            } else if t.on[w] {
                t.low[v] = t.low[v].min(t.index[w].unwrap());
            }
        }
        if Some(t.low[v]) == t.index[v] {
            let mut comp = vec![];
            while let Some(w) = t.stack.pop() {
                t.on[w] = false;
                comp.push(w);
                if w == v {
                    break;
                }
            }
            let self_loop = comp.len() == 1 && t.adj[v].contains(&v);
            if comp.len() > 1 || self_loop {
                t.out.push(comp);
            }
        }
    }
    let n = ids.len();
    let mut t = T { adj: &adj, index: vec![None; n], low: vec![0; n], on: vec![false; n], stack: vec![], next: 0, out: vec![] };
    for v in 0..n {
        if t.index[v].is_none() {
            strong(&mut t, v);
        }
    }
    t.out.into_iter().map(|c| c.into_iter().map(|i| ids[i].to_string()).collect()).collect()
}

fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

fn check_ports_unique(c: &mut Ctx, n: &Node, ports: &[String]) {
    let mut seen = BTreeSet::new();
    for p in ports {
        if blank(p) {
            c.err(Some(&n.id), "blank_port", "Every branch needs a name.");
        } else if !seen.insert(p) {
            c.err(Some(&n.id), "duplicate_port", format!("Two branches are both called \"{p}\"."));
        }
    }
}

pub fn check_https_url(raw: &str) -> Result<(), String> {
    let u = url::Url::parse(raw.trim()).map_err(|_| "Enter a full web address that starts with https://".to_string())?;
    if u.scheme() != "https" {
        return Err("Webhooks must use https://".into());
    }
    match u.host() {
        None => Err("The address has no host.".into()),
        Some(url::Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            if d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local") || d.ends_with(".internal") || !d.contains('.') {
                Err("Webhooks can't point to an internal address.".into())
            } else {
                Ok(())
            }
        }
        Some(url::Host::Ipv4(ip)) => {
            if ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() || ip.octets()[0] == 100 && (ip.octets()[1] & 0xC0) == 64 {
                Err("Webhooks can't point to a private address.".into())
            } else {
                Ok(())
            }
        }
        Some(url::Host::Ipv6(ip)) => {
            let s = ip.segments();
            if ip.is_loopback() || ip.is_unspecified() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 {
                Err("Webhooks can't point to a private address.".into())
            } else {
                Ok(())
            }
        }
    }
}

fn check_node(c: &mut Ctx, graph: &Graph, n: &Node, opts: &ValidateOptions) {
    let id = Some(n.id.as_str());
    match &n.config {
        NodeKind::TagAdded { tag } | NodeKind::AddTag { tag } | NodeKind::RemoveTag { tag } => {
            if blank(tag) {
                c.err(id, "missing", "Pick a tag.");
            }
        }
        NodeKind::DateReached { field, at_hour, .. } => {
            if blank(field) {
                c.err(id, "missing", "Pick the date field.");
            }
            if *at_hour > 23 {
                c.err(id, "bad_hour", "Hour must be 0 to 23.");
            }
        }
        NodeKind::IfElse { conditions, .. } => {
            if conditions.is_empty() {
                c.err(id, "missing", "Add at least one condition.");
            }
            for cond in conditions {
                match cond {
                    Condition::HasTag { tag } | Condition::NotHasTag { tag } if blank(tag) => c.err(id, "missing", "A tag condition has no tag."),
                    Condition::Text { value_ref, .. } | Condition::Number { value_ref, .. } if blank(value_ref) => c.err(id, "missing", "A condition has no field."),
                    Condition::ScoreBand { band } if blank(band) => c.err(id, "missing", "Pick a score band."),
                    _ => {}
                }
            }
        }
        NodeKind::AnswerMatch { value_ref, options } => {
            if blank(value_ref) {
                c.err(id, "missing", "Say which answer to check.");
            }
            if options.is_empty() {
                c.err(id, "missing", "Add at least one branch.");
            }
            for o in options {
                if o.matches.iter().all(|m| blank(m)) {
                    c.err(id, "missing", format!("Branch \"{}\" has no matching answers.", if o.label.is_empty() { &o.port } else { &o.label }));
                }
            }
            check_ports_unique(c, n, &n.config.ports());
        }
        NodeKind::Meaning { value_ref, labels, .. } => {
            if blank(value_ref) {
                c.err(id, "missing", "Say which text the AI should read.");
            }
            if labels.len() < 2 {
                c.err(id, "missing", "Add at least two branches.");
            }
            check_ports_unique(c, n, &n.config.ports());
        }
        NodeKind::NumberCompare { value_ref, .. } => {
            if blank(value_ref) {
                c.err(id, "missing", "Say which number to check.");
            }
        }
        NodeKind::RandomSplit { branches } => {
            if branches.len() < 2 {
                c.err(id, "missing", "A split needs at least two branches.");
            }
            if branches.iter().map(|b| b.weight as u64).sum::<u64>() == 0 {
                c.err(id, "bad_weights", "Give at least one branch a share above 0.");
            }
            check_ports_unique(c, n, &n.config.ports());
        }
        NodeKind::Wait { amount, unit } => {
            if *amount == 0 {
                c.err(id, "bad_wait", "Wait must be at least 1.");
            }
            if (*amount as i64) * unit.seconds() > 366 * 86_400 {
                c.err(id, "bad_wait", "Waits can be up to a year.");
            }
        }
        NodeKind::WaitUntil { value_ref, .. } => {
            if blank(value_ref) {
                c.err(id, "missing", "Say which date to wait for.");
            }
        }
        NodeKind::TimeWindow { days, start, end, timezone } => {
            if days.is_empty() || days.iter().any(|d| *d > 6) {
                c.err(id, "bad_days", "Pick at least one day.");
            }
            let s = NaiveTime::parse_from_str(start, "%H:%M");
            let e = NaiveTime::parse_from_str(end, "%H:%M");
            match (s, e) {
                (Ok(s), Ok(e)) if s < e => {}
                (Ok(_), Ok(_)) => c.err(id, "bad_window", "The end time must be after the start time."),
                _ => c.err(id, "bad_window", "Times must look like 09:00."),
            }
            if let Some(tz) = timezone.as_deref().filter(|t| !blank(t)) {
                if tz.parse::<chrono_tz::Tz>().is_err() {
                    c.err(id, "bad_timezone", format!("\"{tz}\" isn't a time zone name, like America/New_York."));
                }
            }
        }
        NodeKind::SendEmail { subject, body, template_id, .. } => {
            if template_id.as_deref().map(blank).unwrap_or(true) && (blank(subject) || blank(body)) {
                c.err(id, "missing", "Write a subject and a message, or pick a saved template.");
            }
        }
        NodeKind::UpdateField { field, .. } => {
            if blank(field) {
                c.err(id, "missing", "Pick the field to update.");
            }
        }
        NodeKind::MoveDealStage { pipeline_id, stage_id } => {
            if blank(pipeline_id) || blank(stage_id) {
                c.err(id, "missing", "Pick the pipeline and stage.");
            }
        }
        NodeKind::CreateTask { title, .. } => {
            if blank(title) {
                c.err(id, "missing", "Name the task.");
            }
        }
        NodeKind::AssignOwner { mode, user_id, group_id, .. } => match mode {
            AssignMode::Fixed if user_id.as_deref().map(blank).unwrap_or(true) => c.err(id, "missing", "Pick the person."),
            AssignMode::RoundRobin if group_id.as_deref().map(blank).unwrap_or(true) => c.err(id, "missing", "Pick the round-robin group."),
            _ => {}
        },
        NodeKind::NotifyTeam { message, notify_owner, user_ids } => {
            if blank(message) {
                c.err(id, "missing", "Write the alert.");
            }
            if !notify_owner && user_ids.is_empty() {
                c.err(id, "missing", "Pick who gets the alert.");
            }
        }
        NodeKind::Webhook { url, method, body } => {
            if let Err(e) = check_https_url(url) {
                c.err(id, "bad_url", e);
            }
            if !["POST", "PUT"].contains(&method.to_ascii_uppercase().as_str()) {
                c.err(id, "bad_method", "Use POST or PUT.");
            }
            if let Some(b) = body.as_deref().filter(|b| !blank(b)) {
                // Merge fields are replaced at run time, so only check the shape loosely.
                let probe = crate::render::strip_merges(b);
                if serde_json::from_str::<serde_json::Value>(&probe).is_err() {
                    c.warn(id, "body_not_json", "The body doesn't look like JSON.");
                }
            }
        }
        NodeKind::RespondrMessage { message, .. } => {
            if blank(message) {
                c.err(id, "missing", "Write the text or call script.");
            }
        }
        NodeKind::AgentHandoff { agent_id, .. } => {
            if blank(agent_id) {
                c.err(id, "missing", "Pick the agent.");
            }
        }
        NodeKind::IncentiveLink { campaign_id, save_as, .. } => {
            if blank(campaign_id) {
                c.err(id, "missing", "Pick the IncentiveSwift campaign.");
            }
            if blank(save_as) || !save_as.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
                c.err(id, "bad_var", "Save as must be letters, numbers or _.");
            }
        }
        _ => {}
    }

    // Plain blocks with no line out simply end there; warn so it's on purpose.
    if !n.config.is_trigger() && !matches!(n.config, NodeKind::End { .. }) {
        let missing: Vec<String> = n.config.ports().into_iter().filter(|p| graph.edge_from(&n.id, p).is_none()).collect();
        if missing.len() == n.config.ports().len() && !missing.is_empty() && n.config.ports().len() == 1 {
            // A last block with nothing after it is fine.
        } else if !missing.is_empty() && n.config.ports().len() > 1 {
            c.warn(id, "open_branch", format!("Branch {} has no line, so those contacts stop here.", missing.join(", ")));
        }
    } else if n.config.is_trigger() && graph.outgoing(&n.id).next().is_none() {
        c.err(id, "trigger_alone", "Connect the start block to the first step.");
    }

    // Never-say phrases
    for (field, text) in n.config.copy_fields() {
        let low = text.to_lowercase();
        for phrase in opts.never_say {
            let p = phrase.trim().to_lowercase();
            if !p.is_empty() && low.contains(&p) {
                c.warn(id, "never_say", format!("The {field} uses \"{phrase}\", which is on the brand's never-say list."));
            }
        }
    }
}
