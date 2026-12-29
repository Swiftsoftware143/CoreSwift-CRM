//! Template library and the AI-assisted setup.
//!
//! A template is a ready-made graph with `[[placeholders]]` plus the list of
//! setup questions it needs. When a user picks one, the screen asks only the
//! questions the brand profile can't already answer, the AI can suggest answers
//! and rewrite the copy in the brand's tone, and `apply` builds a draft flow.
//! Brand answers are saved so the next template asks only what's new.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::ai::{CopySlot, SetupQuestionView, SetupRequest};
use crate::model::{BrandProfile, Edge, Flow, FlowSettings, Graph, Node, Position};
use crate::nodes::NodeKind;
use crate::render::fill_placeholders;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Saved on the brand profile and reused by later templates.
    Brand,
    /// Asked per automation; the last answer is offered as a prefill.
    Flow,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Question {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub help: String,
    /// text, long_text, url, yes_no, choice, list, calendar, incentive_campaign, tag
    pub kind: String,
    pub scope: Scope,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub default: Option<Value>,
    /// Only asked when this other answer is yes.
    #[serde(default)]
    pub show_if: Option<String>,
}

fn q(key: &str, label: &str, kind: &str, scope: Scope, required: bool) -> Question {
    Question { key: key.into(), label: label.into(), help: String::new(), kind: kind.into(), scope, required, options: vec![], default: None, show_if: None }
}

/// Questions shared by every template. Templates list the keys they use.
pub fn question_catalog() -> Vec<Question> {
    let mut v = vec![
        q("brand_name", "What's the business called?", "text", Scope::Brand, true),
        q("sender_name", "Who should messages come from?", "text", Scope::Brand, false),
        q("business_type", "What kind of business is it?", "text", Scope::Brand, false),
        q("tone", "How should messages sound?", "choice", Scope::Brand, false),
        q("never_say", "Words or promises to never use", "list", Scope::Brand, false),
        q("automation_name", "Name this automation", "text", Scope::Flow, true),
        q("campaign_name", "Campaign name (for your reports)", "text", Scope::Flow, false),
        q("desired_outcome", "What should people do after these messages?", "text", Scope::Flow, false),
        q("redirect_link", "Where should the main link send people?", "url", Scope::Flow, false),
        q("uses_calendar", "Does this involve booking on one of your calendars?", "yes_no", Scope::Flow, false),
        q("calendar_id", "Which calendar?", "calendar", Scope::Flow, true),
        q("uses_sms", "Also send texts through MissedCall Respondr?", "yes_no", Scope::Flow, false),
        q("uses_incentive", "Add an IncentiveSwift offer?", "yes_no", Scope::Flow, false),
        q("incentive_campaign_id", "Which IncentiveSwift campaign?", "incentive_campaign", Scope::Flow, true),
    ];
    for x in v.iter_mut() {
        match x.key.as_str() {
            "tone" => {
                x.options = ["friendly", "professional", "upbeat", "calm", "straight to the point"].map(String::from).to_vec();
                x.default = Some(json!("friendly"));
            }
            "never_say" => x.help = "One per line, e.g. \"cheap\", \"guaranteed results\".".into(),
            "sender_name" => x.help = "A person's name or the business name.".into(),
            "redirect_link" => x.help = "A page on your site, a booking page or an offer page.".into(),
            "calendar_id" => x.show_if = Some("uses_calendar".into()),
            "incentive_campaign_id" => x.show_if = Some("uses_incentive".into()),
            "uses_calendar" | "uses_sms" | "uses_incentive" => x.default = Some(json!(false)),
            _ => {}
        }
    }
    v
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateNode {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    /// Dropped (and the line re-joined) unless this answer is yes.
    #[serde(default)]
    pub requires: Option<String>,
    #[serde(default)]
    pub position: Option<Position>,
    pub config: Value,
}

/// Edges in template files may be written short: ["from", "port", "to"].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TemplateEdge {
    Short(String, String, String),
    Full(Edge),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Template {
    pub key: String,
    pub name: String,
    /// Same values as the automation type dropdown.
    pub category: String,
    pub description: String,
    #[serde(default)]
    pub outcome: String,
    /// Keys from `question_catalog()`.
    #[serde(default)]
    pub questions: Vec<String>,
    /// Questions only this template needs.
    #[serde(default)]
    pub extra_questions: Vec<Question>,
    /// Default answers for this template (e.g. automation_name).
    #[serde(default)]
    pub defaults: Map<String, Value>,
    #[serde(default)]
    pub settings: FlowSettings,
    pub nodes: Vec<TemplateNode>,
    pub edges: Vec<TemplateEdge>,
}

pub const CATEGORIES: &[(&str, &str)] = &[
    ("lead_capture", "New leads"),
    ("nurture", "Welcome and nurture"),
    ("reminder", "Reminders"),
    ("follow_up", "Follow-up"),
    ("after_sale", "After the sale"),
    ("re_engagement", "Win back"),
    ("alert", "Team alerts"),
    ("celebration", "Birthdays and dates"),
    ("custom", "Custom"),
];

const BUILTIN: &[&str] = &[
    include_str!("../templates/speed_to_lead.json"),
    include_str!("../templates/welcome_series.json"),
    include_str!("../templates/booking_reminders.json"),
    include_str!("../templates/no_show_rescue.json"),
    include_str!("../templates/quote_follow_up.json"),
    include_str!("../templates/deal_won_onboarding.json"),
    include_str!("../templates/review_request.json"),
    include_str!("../templates/re_engagement.json"),
    include_str!("../templates/hot_lead_alert.json"),
    include_str!("../templates/birthday.json"),
    include_str!("../templates/link_click_offer.json"),
];

#[derive(Debug, Clone, Default)]
pub struct TemplateLibrary {
    pub templates: Vec<Template>,
}

#[derive(Debug, thiserror::Error)]
pub enum TemplateError {
    #[error("template file {0}: {1}")]
    Parse(String, String),
    #[error("no template called {0}")]
    NotFound(String),
    #[error("please answer: {}", .0.join(", "))]
    Missing(Vec<String>),
    #[error("the template built an invalid block: {0}")]
    Build(String),
}

impl TemplateLibrary {
    pub fn builtin() -> Result<Self, TemplateError> {
        let mut lib = Self::default();
        for (i, raw) in BUILTIN.iter().enumerate() {
            lib.add_json(raw).map_err(|e| TemplateError::Parse(format!("builtin #{i}"), e.to_string()))?;
        }
        Ok(lib)
    }

    pub fn add_json(&mut self, raw: &str) -> Result<(), serde_json::Error> {
        let t: Template = serde_json::from_str(raw)?;
        self.templates.retain(|x| x.key != t.key);
        self.templates.push(t);
        Ok(())
    }

    /// Adds every *.json file in a folder (your own templates; same key replaces a built-in one).
    pub fn load_dir(&mut self, dir: &std::path::Path) -> Result<usize, TemplateError> {
        let mut n = 0;
        let rd = std::fs::read_dir(dir).map_err(|e| TemplateError::Parse(dir.display().to_string(), e.to_string()))?;
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let raw = std::fs::read_to_string(&p).map_err(|e| TemplateError::Parse(p.display().to_string(), e.to_string()))?;
            self.add_json(&raw).map_err(|e| TemplateError::Parse(p.display().to_string(), e.to_string()))?;
            n += 1;
        }
        Ok(n)
    }

    pub fn get(&self, key: &str) -> Result<&Template, TemplateError> {
        self.templates.iter().find(|t| t.key == key).ok_or_else(|| TemplateError::NotFound(key.into()))
    }

    /// Short list for the picker, grouped by category.
    pub fn summary(&self) -> Value {
        let groups: Vec<Value> = CATEGORIES
            .iter()
            .filter_map(|(k, label)| {
                let items: Vec<Value> = self
                    .templates
                    .iter()
                    .filter(|t| t.category == *k)
                    .map(|t| json!({ "key": t.key, "name": t.name, "description": t.description, "outcome": t.outcome, "blocks": t.nodes.len() }))
                    .collect();
                if items.is_empty() {
                    None
                } else {
                    Some(json!({ "category": k, "label": label, "templates": items }))
                }
            })
            .collect();
        json!({ "categories": groups })
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.trim().to_lowercase().as_str(), "yes" | "true" | "y" | "1"),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::Array(a)) => !a.is_empty(),
        _ => false,
    }
}

/// For `requires`: yes/true, or any filled-in value other than "no".
fn present(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => {
            let t = s.trim().to_lowercase();
            !t.is_empty() && !matches!(t.as_str(), "no" | "false" | "n" | "0")
        }
        other => truthy(other),
    }
}

fn empty(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    }
}

impl Template {
    pub fn all_questions(&self) -> Vec<Question> {
        let cat = question_catalog();
        let mut out: Vec<Question> = self.questions.iter().filter_map(|k| cat.iter().find(|q| &q.key == k).cloned()).collect();
        out.extend(self.extra_questions.iter().cloned());
        out
    }

    /// Answers known before the user types anything: question defaults,
    /// template defaults, saved brand answers, then recent per-automation answers.
    pub fn known_answers(&self, profile: &BrandProfile) -> Map<String, Value> {
        let mut m = Map::new();
        for qn in self.all_questions() {
            if let Some(d) = &qn.default {
                m.insert(qn.key.clone(), d.clone());
            }
        }
        m.insert("automation_name".into(), json!(self.name));
        if !self.outcome.is_empty() {
            m.insert("desired_outcome".into(), json!(self.outcome));
        }
        for (k, v) in &self.defaults {
            m.insert(k.clone(), v.clone());
        }
        for qn in self.all_questions() {
            let saved = match qn.scope {
                Scope::Brand => profile.answers.get(&qn.key),
                Scope::Flow => profile.recent.get(&qn.key),
            };
            if let Some(v) = saved.filter(|v| !empty(Some(v))) {
                m.insert(qn.key.clone(), v.clone());
            }
        }
        m
    }

    /// The setup screen: each question with its prefill and whether it was already answered.
    /// Brand questions answered before are marked `saved` so the screen can fold them away.
    pub fn setup_view(&self, profile: &BrandProfile) -> Value {
        let known = self.known_answers(profile);
        let qs: Vec<Value> = self
            .all_questions()
            .into_iter()
            .map(|qn| {
                let saved = qn.scope == Scope::Brand && !empty(profile.answers.get(&qn.key));
                json!({
                    "key": qn.key, "label": qn.label, "help": qn.help, "kind": qn.kind,
                    "scope": qn.scope, "required": qn.required, "options": qn.options,
                    "show_if": qn.show_if, "prefill": known.get(&qn.key), "saved": saved,
                })
            })
            .collect();
        let to_ask = qs.iter().filter(|q| !q["saved"].as_bool().unwrap_or(false)).count();
        json!({ "template": { "key": self.key, "name": self.name, "description": self.description, "category": self.category }, "questions": qs, "to_ask": to_ask })
    }

    fn missing(&self, answers: &Map<String, Value>) -> Vec<String> {
        self.all_questions()
            .into_iter()
            .filter(|qn| qn.required)
            .filter(|qn| qn.show_if.as_ref().map(|k| truthy(answers.get(k))).unwrap_or(true))
            .filter(|qn| empty(answers.get(&qn.key)))
            .map(|qn| qn.label)
            .collect()
    }

    /// Builds the request for `AiAssistant::setup_suggest`.
    pub fn setup_request(&self, tenant: &str, profile: &BrandProfile, answers: &Map<String, Value>, goal: Option<String>) -> SetupRequest {
        let mut known = self.known_answers(profile);
        for (k, v) in answers {
            known.insert(k.clone(), v.clone());
        }
        let questions = self
            .all_questions()
            .into_iter()
            .filter(|qn| empty(known.get(&qn.key)))
            .map(|qn| SetupQuestionView { key: qn.key, label: qn.label, kind: qn.kind, options: qn.options })
            .collect();
        let copy = self
            .nodes
            .iter()
            .filter_map(|n| serde_json::from_value::<NodeKind>(n.config.clone()).ok().map(|k| (n.id.clone(), k)))
            .flat_map(|(id, k)| k.copy_fields().into_iter().map(|(f, t)| CopySlot { node_id: id.clone(), field: f.to_string(), text: t.to_string() }).collect::<Vec<_>>())
            .collect();
        SetupRequest { tenant_id: tenant.into(), template_name: self.name.clone(), template_description: self.description.clone(), questions, known, goal, copy }
    }

    /// Builds a draft flow (never switched on) from the answers.
    /// Returns the flow and the updated brand profile to save.
    pub fn apply(&self, tenant: &str, user: Option<String>, profile: &BrandProfile, answers: &Map<String, Value>, copy: &[CopySlot]) -> Result<(Flow, BrandProfile), TemplateError> {
        let mut all = self.known_answers(profile);
        for (k, v) in answers {
            if !v.is_null() {
                all.insert(k.clone(), v.clone());
            }
        }
        if empty(all.get("sender_name")) {
            if let Some(b) = all.get("brand_name").cloned() {
                all.insert("sender_name".into(), b);
            }
        }
        let missing = self.missing(&all);
        if !missing.is_empty() {
            return Err(TemplateError::Missing(missing));
        }
        // Lists (never_say) read as lines in copy; yes/no read as yes/no.
        let mut fill = all.clone();
        for (_, v) in fill.iter_mut() {
            if let Value::Bool(b) = v {
                *v = json!(if *b { "yes" } else { "no" });
            }
        }

        // Drop optional blocks and re-join the lines around them.
        let keep: Vec<&TemplateNode> = self.nodes.iter().filter(|n| n.requires.as_ref().map(|k| present(all.get(k))).unwrap_or(true)).collect();
        let dropped: Vec<String> = self.nodes.iter().filter(|n| !keep.iter().any(|k| k.id == n.id)).map(|n| n.id.clone()).collect();
        let mut edges: Vec<Edge> = self
            .edges
            .iter()
            .enumerate()
            .map(|(i, e)| match e {
                TemplateEdge::Short(f, p, t) => Edge { id: format!("e{}", i + 1), from: f.clone(), port: p.clone(), to: t.clone() },
                TemplateEdge::Full(e) => e.clone(),
            })
            .collect();
        for gone in &dropped {
            let out = edges.iter().find(|e| &e.from == gone).map(|e| e.to.clone());
            for e in edges.iter_mut().filter(|e| &e.to == gone) {
                if let Some(t) = &out {
                    e.to = t.clone();
                }
            }
            edges.retain(|e| &e.from != gone && &e.to != gone);
        }

        let mut nodes = vec![];
        for tn in keep {
            let mut cfg = tn.config.clone();
            map_strings(&mut cfg, &|s| fill_placeholders(s, &fill));
            let mut kind: NodeKind = serde_json::from_value(cfg).map_err(|e| TemplateError::Build(format!("{}: {e}", tn.id)))?;
            for c in copy.iter().filter(|c| c.node_id == tn.id) {
                kind.set_copy_field(&c.field, c.text.clone());
            }
            nodes.push(Node {
                id: tn.id.clone(),
                label: tn.label.as_ref().map(|l| fill_placeholders(l, &fill)),
                position: tn.position.unwrap_or_default(),
                note: None,
                config: kind,
            });
        }
        let mut graph = Graph { nodes, edges };
        graph.auto_layout_if_unplaced();

        let name = all.get("automation_name").map(crate::render::as_text).unwrap_or_else(|| self.name.clone());
        let mut flow = Flow::new(tenant, &name, &self.category, user);
        flow.description = self.description.clone();
        flow.draft = graph;
        let mut settings = serde_json::to_value(&self.settings).unwrap_or(Value::Null);
        map_strings(&mut settings, &|s| fill_placeholders(s, &fill));
        flow.settings = serde_json::from_value(settings).unwrap_or_else(|_| self.settings.clone());
        flow.template_key = Some(self.key.clone());

        let mut p = profile.clone();
        for qn in self.all_questions() {
            if let Some(v) = all.get(&qn.key).filter(|v| !empty(Some(v))) {
                match qn.scope {
                    Scope::Brand => {
                        p.answers.insert(qn.key.clone(), v.clone());
                    }
                    Scope::Flow if !matches!(qn.key.as_str(), "automation_name" | "campaign_name" | "desired_outcome") => {
                        p.recent.insert(qn.key.clone(), v.clone());
                    }
                    _ => {}
                }
            }
        }
        p.updated_at = Some(chrono::Utc::now());
        Ok((flow, p))
    }
}

fn map_strings(v: &mut Value, f: &dyn Fn(&str) -> String) {
    match v {
        Value::String(s) => *s = f(s),
        Value::Array(a) => a.iter_mut().for_each(|x| map_strings(x, f)),
        Value::Object(o) => o.values_mut().for_each(|x| map_strings(x, f)),
        _ => {}
    }
}

/// Never-say list from the profile, as plain strings.
pub fn never_say(profile: &BrandProfile) -> Vec<String> {
    match profile.answers.get("never_say") {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        Some(Value::String(s)) => s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect(),
        _ => vec![],
    }
}
