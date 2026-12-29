//! Block types. Each variant is one block on the canvas; its fields are the
//! settings shown in the side panel. `catalog()` describes them for the screen.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BookingEvent {
    #[default]
    Booked,
    Rescheduled,
    Cancelled,
    NoShow,
    Completed,
}

impl BookingEvent {
    pub fn as_str(&self) -> &'static str {
        match self {
            BookingEvent::Booked => "booked",
            BookingEvent::Rescheduled => "rescheduled",
            BookingEvent::Cancelled => "cancelled",
            BookingEvent::NoShow => "no_show",
            BookingEvent::Completed => "completed",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextOp {
    Equals,
    NotEquals,
    Contains,
    NotContains,
    StartsWith,
    IsEmpty,
    IsNotEmpty,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NumOp {
    Gt,
    Gte,
    Lt,
    Lte,
    Eq,
    Ne,
}

impl NumOp {
    pub fn test(&self, a: f64, b: f64) -> bool {
        match self {
            NumOp::Gt => a > b,
            NumOp::Gte => a >= b,
            NumOp::Lt => a < b,
            NumOp::Lte => a <= b,
            NumOp::Eq => (a - b).abs() < f64::EPSILON,
            NumOp::Ne => (a - b).abs() >= f64::EPSILON,
        }
    }
}

/// One test inside an if/else block.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Condition {
    HasTag { tag: String },
    NotHasTag { tag: String },
    /// `value_ref`: "contact.city", "event.answers.service", "var.incentive_link", or a bare field name.
    Text { value_ref: String, op: TextOp, #[serde(default)] value: String },
    Number { value_ref: String, op: NumOp, value: f64 },
    ScoreBand { band: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnswerOption {
    /// Output port name (also the line label on the canvas).
    pub port: String,
    #[serde(default)]
    pub label: String,
    /// Answers that send the contact down this port (case-insensitive).
    pub matches: Vec<String>,
    /// Match when the answer contains any entry, not only when it equals one.
    #[serde(default)]
    pub contains: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeaningLabel {
    pub port: String,
    pub label: String,
    /// Plain description the AI reads to decide, e.g. "wants a price or to book now".
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SplitBranch {
    pub port: String,
    #[serde(default)]
    pub label: String,
    pub weight: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TimeUnit {
    Minutes,
    Hours,
    Days,
}

impl TimeUnit {
    pub fn seconds(&self) -> i64 {
        match self {
            TimeUnit::Minutes => 60,
            TimeUnit::Hours => 3600,
            TimeUnit::Days => 86_400,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssignMode {
    Fixed,
    RoundRobin,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RespondrChannel {
    Sms,
    Voice,
}

impl RespondrChannel {
    pub fn as_str(&self) -> &'static str {
        match self {
            RespondrChannel::Sms => "sms",
            RespondrChannel::Voice => "voice",
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_nine() -> u8 {
    9
}
fn default_post() -> String {
    "POST".into()
}
fn default_incentive_var() -> String {
    "incentive_link".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeKind {
    // ---------- Triggers (start blocks) ----------
    ContactCreated {
        /// Only contacts from this source (form, import, api, manual). Empty = any.
        #[serde(default)]
        source: Option<String>,
    },
    TagAdded { tag: String },
    FormSubmitted {
        #[serde(default)]
        form_id: Option<String>,
    },
    Booking {
        #[serde(default)]
        calendar_id: Option<String>,
        #[serde(default)]
        event: BookingEvent,
    },
    DealStageChanged {
        #[serde(default)]
        pipeline_id: Option<String>,
        #[serde(default)]
        to_stage: Option<String>,
    },
    /// A tracked link was clicked (survey, offer, outgoing link).
    LinkClicked {
        #[serde(default)]
        link_id: Option<String>,
    },
    ScoreBandChanged {
        /// hot, warm, cold... Empty = any change.
        #[serde(default)]
        band: Option<String>,
    },
    /// A date field on the contact is reached (birthday, renewal, last activity + 60 days).
    DateReached {
        field: String,
        /// Days after the date (negative = before).
        #[serde(default)]
        offset_days: i32,
        /// Hour of day to start, in the business's time zone.
        #[serde(default = "default_nine")]
        at_hour: u8,
        /// Repeat every year on the same month and day (birthdays, anniversaries).
        #[serde(default)]
        yearly: bool,
    },
    /// Started by hand, from a list, or by another system through the API.
    Manual {},

    // ---------- Logic ----------
    IfElse {
        #[serde(default)]
        mode: MatchMode,
        conditions: Vec<Condition>,
    },
    AnswerMatch { value_ref: String, options: Vec<AnswerOption> },
    /// Routes by what the answer means, using the AI hook.
    Meaning {
        value_ref: String,
        #[serde(default)]
        question: String,
        labels: Vec<MeaningLabel>,
    },
    NumberCompare { value_ref: String, op: NumOp, value: f64 },
    RandomSplit { branches: Vec<SplitBranch> },
    Wait { amount: u32, unit: TimeUnit },
    /// Waits until a date in the event or on the contact, plus an offset
    /// (e.g. booking start minus 24 hours).
    WaitUntil {
        value_ref: String,
        #[serde(default)]
        offset_minutes: i64,
    },
    /// Holds the contact until the time falls inside this window.
    TimeWindow {
        /// 0 = Monday ... 6 = Sunday
        days: Vec<u8>,
        start: String,
        end: String,
        #[serde(default)]
        timezone: Option<String>,
    },
    End {
        #[serde(default)]
        reason: Option<String>,
    },

    // ---------- Actions ----------
    /// Sent through CoreSwift's own mailer.
    SendEmail {
        subject: String,
        body: String,
        #[serde(default)]
        from_name: Option<String>,
        /// A saved CoreSwift email template, if any. Subject/body are then fallbacks.
        #[serde(default)]
        template_id: Option<String>,
        /// Counts toward the marketing part of the message cap.
        #[serde(default)]
        marketing: bool,
    },
    AddTag { tag: String },
    RemoveTag { tag: String },
    UpdateField { field: String, value: String },
    MoveDealStage { pipeline_id: String, stage_id: String },
    CreateTask {
        title: String,
        #[serde(default)]
        due_in_hours: Option<u32>,
        /// User id. Empty = the contact's owner.
        #[serde(default)]
        assign_to: Option<String>,
    },
    AssignOwner {
        mode: AssignMode,
        #[serde(default)]
        user_id: Option<String>,
        #[serde(default)]
        group_id: Option<String>,
        #[serde(default = "default_true")]
        only_if_unassigned: bool,
    },
    NotifyTeam {
        message: String,
        #[serde(default = "default_true")]
        notify_owner: bool,
        #[serde(default)]
        user_ids: Vec<String>,
    },
    Webhook {
        url: String,
        #[serde(default = "default_post")]
        method: String,
        #[serde(default)]
        body: Option<String>,
    },
    /// Hands a text or a call to MissedCall Respondr, which sends it.
    RespondrMessage {
        channel: RespondrChannel,
        message: String,
        #[serde(default)]
        marketing: bool,
    },
    /// Hands the conversation to an Agent Hub agent.
    AgentHandoff {
        agent_id: String,
        #[serde(default)]
        instructions: String,
    },
    /// Gets this contact's link for an IncentiveSwift campaign and saves it as a
    /// variable (default `incentive_link`) for later blocks: `{{incentive_link}}`.
    IncentiveLink {
        campaign_id: String,
        #[serde(default)]
        campaign_name: Option<String>,
        #[serde(default = "default_incentive_var")]
        save_as: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Trigger,
    Logic,
    Action,
}

impl NodeKind {
    pub fn type_name(&self) -> &'static str {
        match self {
            NodeKind::ContactCreated { .. } => "contact_created",
            NodeKind::TagAdded { .. } => "tag_added",
            NodeKind::FormSubmitted { .. } => "form_submitted",
            NodeKind::Booking { .. } => "booking",
            NodeKind::DealStageChanged { .. } => "deal_stage_changed",
            NodeKind::LinkClicked { .. } => "link_clicked",
            NodeKind::ScoreBandChanged { .. } => "score_band_changed",
            NodeKind::DateReached { .. } => "date_reached",
            NodeKind::Manual {} => "manual",
            NodeKind::IfElse { .. } => "if_else",
            NodeKind::AnswerMatch { .. } => "answer_match",
            NodeKind::Meaning { .. } => "meaning",
            NodeKind::NumberCompare { .. } => "number_compare",
            NodeKind::RandomSplit { .. } => "random_split",
            NodeKind::Wait { .. } => "wait",
            NodeKind::WaitUntil { .. } => "wait_until",
            NodeKind::TimeWindow { .. } => "time_window",
            NodeKind::End { .. } => "end",
            NodeKind::SendEmail { .. } => "send_email",
            NodeKind::AddTag { .. } => "add_tag",
            NodeKind::RemoveTag { .. } => "remove_tag",
            NodeKind::UpdateField { .. } => "update_field",
            NodeKind::MoveDealStage { .. } => "move_deal_stage",
            NodeKind::CreateTask { .. } => "create_task",
            NodeKind::AssignOwner { .. } => "assign_owner",
            NodeKind::NotifyTeam { .. } => "notify_team",
            NodeKind::Webhook { .. } => "webhook",
            NodeKind::RespondrMessage { .. } => "respondr_message",
            NodeKind::AgentHandoff { .. } => "agent_handoff",
            NodeKind::IncentiveLink { .. } => "incentive_link",
        }
    }

    pub fn group(&self) -> Group {
        match self {
            NodeKind::ContactCreated { .. }
            | NodeKind::TagAdded { .. }
            | NodeKind::FormSubmitted { .. }
            | NodeKind::Booking { .. }
            | NodeKind::DealStageChanged { .. }
            | NodeKind::LinkClicked { .. }
            | NodeKind::ScoreBandChanged { .. }
            | NodeKind::DateReached { .. }
            | NodeKind::Manual {} => Group::Trigger,
            NodeKind::IfElse { .. }
            | NodeKind::AnswerMatch { .. }
            | NodeKind::Meaning { .. }
            | NodeKind::NumberCompare { .. }
            | NodeKind::RandomSplit { .. }
            | NodeKind::Wait { .. }
            | NodeKind::WaitUntil { .. }
            | NodeKind::TimeWindow { .. }
            | NodeKind::End { .. } => Group::Logic,
            _ => Group::Action,
        }
    }

    pub fn is_trigger(&self) -> bool {
        self.group() == Group::Trigger
    }

    /// Blocks that pause a contact. A loop must pass through one of these.
    pub fn is_wait(&self) -> bool {
        matches!(self, NodeKind::Wait { .. } | NodeKind::WaitUntil { .. } | NodeKind::TimeWindow { .. })
    }

    /// Sends something to the contact (counts toward the message cap).
    pub fn is_message(&self) -> bool {
        matches!(self, NodeKind::SendEmail { .. } | NodeKind::RespondrMessage { .. })
    }

    /// Output ports, in display order.
    pub fn ports(&self) -> Vec<String> {
        match self {
            NodeKind::IfElse { .. } | NodeKind::NumberCompare { .. } => vec!["yes".into(), "no".into()],
            NodeKind::AnswerMatch { options, .. } => {
                let mut v: Vec<String> = options.iter().map(|o| o.port.clone()).collect();
                v.push("other".into());
                v
            }
            NodeKind::Meaning { labels, .. } => {
                let mut v: Vec<String> = labels.iter().map(|o| o.port.clone()).collect();
                v.push("unsure".into());
                v
            }
            NodeKind::RandomSplit { branches } => branches.iter().map(|b| b.port.clone()).collect(),
            NodeKind::End { .. } => vec![],
            _ => vec!["next".into()],
        }
    }

    /// All text the contact may see (for the "never say" check and AI copy edits).
    pub fn copy_fields(&self) -> Vec<(&'static str, &str)> {
        match self {
            NodeKind::SendEmail { subject, body, .. } => vec![("subject", subject.as_str()), ("body", body.as_str())],
            NodeKind::RespondrMessage { message, .. } => vec![("message", message.as_str())],
            NodeKind::AgentHandoff { instructions, .. } => vec![("instructions", instructions.as_str())],
            _ => vec![],
        }
    }

    pub fn set_copy_field(&mut self, field: &str, text: String) -> bool {
        match (self, field) {
            (NodeKind::SendEmail { subject, .. }, "subject") => *subject = text,
            (NodeKind::SendEmail { body, .. }, "body") => *body = text,
            (NodeKind::RespondrMessage { message, .. }, "message") => *message = text,
            (NodeKind::AgentHandoff { instructions, .. }, "instructions") => *instructions = text,
            _ => return false,
        }
        true
    }
}

/// Turns a label into a port name: "Ready to buy" -> "ready_to_buy".
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut last_us = false;
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_us = false;
        } else if !last_us && !out.is_empty() {
            out.push('_');
            last_us = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "branch".into()
    } else {
        out
    }
}

// ---------------------------------------------------------------------------
// Catalog for the canvas screen
// ---------------------------------------------------------------------------

fn f(key: &str, label: &str, kind: &str) -> Value {
    json!({ "key": key, "label": label, "kind": kind })
}
fn freq(key: &str, label: &str, kind: &str) -> Value {
    json!({ "key": key, "label": label, "kind": kind, "required": true })
}
fn flookup(key: &str, label: &str, lookup: &str, required: bool) -> Value {
    json!({ "key": key, "label": label, "kind": "lookup", "lookup": lookup, "required": required })
}
fn fselect(key: &str, label: &str, options: &[(&str, &str)]) -> Value {
    let opts: Vec<Value> = options.iter().map(|(v, l)| json!({ "value": v, "label": l })).collect();
    json!({ "key": key, "label": label, "kind": "select", "options": opts, "required": true })
}
fn help(mut v: Value, text: &str) -> Value {
    v["help"] = json!(text);
    v
}

fn entry(t: &str, group: &str, label: &str, desc: &str, icon: &str, defaults: Value, fields: Vec<Value>, ports: Value) -> Value {
    json!({
        "type": t, "group": group, "label": label, "description": desc, "icon": icon,
        "defaults": defaults, "fields": fields, "ports": ports
    })
}

/// Metadata the canvas uses to draw the block palette and side-panel forms.
/// `ports` is either a fixed list or `{"from": "<list field>", "extra": [...]}`.
pub fn catalog() -> Value {
    let next = json!(["next"]);
    let yes_no = json!(["yes", "no"]);
    let booking_events = [("booked", "Booked"), ("rescheduled", "Rescheduled"), ("cancelled", "Cancelled"), ("no_show", "No-show"), ("completed", "Completed")];
    let num_ops = [("gt", "is more than"), ("gte", "is at least"), ("lt", "is less than"), ("lte", "is at most"), ("eq", "equals"), ("ne", "is not")];
    let units = [("minutes", "Minutes"), ("hours", "Hours"), ("days", "Days")];
    let value_ref_help = "Where the value comes from: a contact field (city), contact.email, event.answers.service, or var.name.";
    let merge_help = "Merge fields: {{first_name|there}}, {{contact.field}}, {{var.name}}, {{incentive_link}}, {{calendar_link:CALENDAR_ID}}.";

    let types = vec![
        // Triggers
        entry("contact_created", "trigger", "Contact created", "Starts when a new contact is added.", "user-plus",
            json!({"type":"contact_created"}), vec![help(f("source","Only from source","text"),"form, import, api or manual. Leave empty for any.")], next.clone()),
        entry("tag_added", "trigger", "Tag added", "Starts when a contact gets a tag. Link clicks can add tags too.", "tag",
            json!({"type":"tag_added","tag":""}), vec![flookup("tag","Tag","tags",true)], next.clone()),
        entry("form_submitted", "trigger", "Form submitted", "Starts when a form is sent. Answers are in event.answers.", "form",
            json!({"type":"form_submitted"}), vec![flookup("form_id","Form","forms",false)], next.clone()),
        entry("booking", "trigger", "Booking", "Starts on a calendar booking event. The start time is event.starts_at.", "calendar",
            json!({"type":"booking","event":"booked"}), vec![flookup("calendar_id","Calendar","calendars",false), fselect("event","When the booking is", &booking_events)], next.clone()),
        entry("deal_stage_changed", "trigger", "Deal stage changed", "Starts when a deal moves to a stage.", "pipeline",
            json!({"type":"deal_stage_changed"}), vec![flookup("pipeline_id","Pipeline","pipelines",false), json!({"key":"to_stage","label":"Moved to stage","kind":"lookup","lookup":"stages","parent":"pipeline_id"})], next.clone()),
        entry("link_clicked", "trigger", "Link clicked", "Starts when a tracked link is clicked.", "link",
            json!({"type":"link_clicked"}), vec![flookup("link_id","Tracked link","links",false)], next.clone()),
        entry("score_band_changed", "trigger", "Lead score band", "Starts when the lead score moves into a band.", "flame",
            json!({"type":"score_band_changed","band":"hot"}), vec![help(f("band","Band","text"),"hot, warm or cold. Leave empty for any change.")], next.clone()),
        entry("date_reached", "trigger", "Date reached", "Starts on a date field: birthday, renewal, last activity.", "clock",
            json!({"type":"date_reached","field":"birthday","offset_days":0,"at_hour":9,"yearly":true}),
            vec![flookup("field","Date field","date_fields",true), help(f("offset_days","Days after (minus = before)","number"),"0 = on the day."), f("at_hour","Hour of day (0-23)","number"), f("yearly","Every year","bool")], next.clone()),
        entry("manual", "trigger", "Started by hand", "Start contacts from a list, a button, or the API.", "hand",
            json!({"type":"manual"}), vec![], next.clone()),
        // Logic
        entry("if_else", "logic", "If / else", "Checks tags, fields or score, then goes yes or no.", "split",
            json!({"type":"if_else","mode":"all","conditions":[{"kind":"has_tag","tag":""}]}),
            vec![fselect("mode","Match", &[("all","All of these"),("any","Any of these")]), json!({"key":"conditions","label":"Conditions","kind":"conditions","required":true})], yes_no.clone()),
        entry("answer_match", "logic", "Answer match", "Sends the contact down the branch whose answers match.", "list",
            json!({"type":"answer_match","value_ref":"event.answers.","options":[{"port":"option_1","label":"Option 1","matches":[""],"contains":false}]}),
            vec![help(freq("value_ref","Answer to check","text"), value_ref_help),
                 json!({"key":"options","label":"Branches","kind":"rows","required":true,"row":[f("label","Branch name","text"), help(f("matches","Matching answers (one per line)","list"),"Not case sensitive."), f("contains","Match if the answer contains it","bool")]})],
            json!({"from":"options","extra":["other"]})),
        entry("meaning", "logic", "Branch by meaning", "AI reads the answer and picks the branch that fits.", "sparkle",
            json!({"type":"meaning","value_ref":"event.answers.message","question":"What does this person want?","labels":[{"port":"ready","label":"Ready to buy","description":"wants a price, a quote or to book"},{"port":"questions","label":"Has questions","description":"asks how it works or wants more info"}]}),
            vec![help(freq("value_ref","Text to read","text"), value_ref_help), f("question","Question for the AI","text"),
                 json!({"key":"labels","label":"Branches","kind":"rows","required":true,"row":[f("label","Branch name","text"), f("description","What it means","text")]})],
            json!({"from":"labels","extra":["unsure"]})),
        entry("number_compare", "logic", "Compare number", "Compares a number field, then goes yes or no.", "hash",
            json!({"type":"number_compare","value_ref":"score","op":"gte","value":50}),
            vec![help(freq("value_ref","Number to check","text"), value_ref_help), fselect("op","Test", &num_ops), freq("value","Value","number")], yes_no.clone()),
        entry("random_split", "logic", "Random split", "Splits contacts by percentage (A/B tests).", "shuffle",
            json!({"type":"random_split","branches":[{"port":"a","label":"A","weight":50},{"port":"b","label":"B","weight":50}]}),
            vec![json!({"key":"branches","label":"Branches","kind":"rows","required":true,"row":[f("label","Name","text"), f("weight","Share","number")]})],
            json!({"from":"branches","extra":[]})),
        entry("wait", "logic", "Wait", "Pauses for a set time.", "hourglass",
            json!({"type":"wait","amount":1,"unit":"days"}), vec![freq("amount","Wait for","number"), fselect("unit","Unit", &units)], next.clone()),
        entry("wait_until", "logic", "Wait until a date", "Waits until a date, like 24 hours before the booking.", "calendar-clock",
            json!({"type":"wait_until","value_ref":"event.starts_at","offset_minutes":-1440}),
            vec![help(freq("value_ref","Date to wait for","text"),"event.starts_at for bookings, or a contact date field."), help(f("offset_minutes","Minutes after (minus = before)","number"),"-1440 = one day before.")], next.clone()),
        entry("time_window", "logic", "Time window", "Holds contacts until business hours.", "sun",
            json!({"type":"time_window","days":[0,1,2,3,4],"start":"09:00","end":"17:00"}),
            vec![json!({"key":"days","label":"Days","kind":"weekdays","required":true}), freq("start","From (HH:MM)","text"), freq("end","To (HH:MM)","text"), help(f("timezone","Time zone","text"),"Empty = the contact's, then the business's.")], next.clone()),
        entry("end", "logic", "End", "Ends the automation for this contact.", "stop",
            json!({"type":"end"}), vec![f("reason","Reason (for the log)","text")], json!([])),
        // Actions
        entry("send_email", "action", "Send email", "Sends an email through CoreSwift's mailer.", "mail",
            json!({"type":"send_email","subject":"","body":"","marketing":false}),
            vec![freq("subject","Subject","text"), help(freq("body","Message","textarea"), merge_help), f("from_name","From name","text"), flookup("template_id","Saved email template","email_templates",false), help(f("marketing","Marketing message","bool"),"Counts toward the marketing message limit.")], next.clone()),
        entry("add_tag", "action", "Add tag", "Adds a tag to the contact.", "tag", json!({"type":"add_tag","tag":""}), vec![flookup("tag","Tag","tags",true)], next.clone()),
        entry("remove_tag", "action", "Remove tag", "Removes a tag from the contact.", "tag-off", json!({"type":"remove_tag","tag":""}), vec![flookup("tag","Tag","tags",true)], next.clone()),
        entry("update_field", "action", "Update field", "Sets a contact field.", "edit",
            json!({"type":"update_field","field":"","value":""}), vec![flookup("field","Field","fields",true), help(f("value","New value","text"), merge_help)], next.clone()),
        entry("move_deal_stage", "action", "Move deal stage", "Moves the contact's open deal.", "pipeline",
            json!({"type":"move_deal_stage","pipeline_id":"","stage_id":""}), vec![flookup("pipeline_id","Pipeline","pipelines",true), json!({"key":"stage_id","label":"Stage","kind":"lookup","lookup":"stages","parent":"pipeline_id","required":true})], next.clone()),
        entry("create_task", "action", "Create task", "Adds a task for the team.", "check",
            json!({"type":"create_task","title":"","due_in_hours":24}), vec![freq("title","Task","text"), f("due_in_hours","Due in (hours)","number"), help(flookup("assign_to","Assign to","users",false),"Empty = the contact's owner.")], next.clone()),
        entry("assign_owner", "action", "Assign owner", "Gives the contact an owner, fixed or round robin.", "user-check",
            json!({"type":"assign_owner","mode":"round_robin","only_if_unassigned":true}),
            vec![fselect("mode","How", &[("round_robin","Round robin"),("fixed","Always this person")]), flookup("user_id","Person (fixed)","users",false), flookup("group_id","Group (round robin)","groups",false), f("only_if_unassigned","Only if no owner yet","bool")], next.clone()),
        entry("notify_team", "action", "Notify team", "Alerts the owner or chosen people inside CoreSwift.", "bell",
            json!({"type":"notify_team","message":"","notify_owner":true}), vec![help(freq("message","Alert","textarea"), merge_help), f("notify_owner","Tell the owner","bool"), json!({"key":"user_ids","label":"Also tell","kind":"lookup_multi","lookup":"users"})], next.clone()),
        entry("webhook", "action", "Webhook", "Sends the contact's data to another system (https only).", "globe",
            json!({"type":"webhook","url":"https://","method":"POST"}), vec![freq("url","URL","text"), fselect("method","Method", &[("POST","POST"),("PUT","PUT")]), help(f("body","Body (JSON)","textarea"), merge_help)], next.clone()),
        entry("respondr_message", "action", "Text or call (Respondr)", "MissedCall Respondr sends the text or makes the call.", "phone",
            json!({"type":"respondr_message","channel":"sms","message":"","marketing":false}),
            vec![fselect("channel","Channel", &[("sms","Text message"),("voice","Voice call")]), help(freq("message","Message or call script","textarea"), merge_help), help(f("marketing","Marketing message","bool"),"Counts toward the marketing text limit.")], next.clone()),
        entry("agent_handoff", "action", "Hand to AI agent", "An Agent Hub agent takes over the conversation.", "bot",
            json!({"type":"agent_handoff","agent_id":"","instructions":""}), vec![flookup("agent_id","Agent","agents",true), f("instructions","What the agent should do","textarea")], next.clone()),
        entry("incentive_link", "action", "Add incentive link", "Gets the contact's IncentiveSwift link for later messages.", "gift",
            json!({"type":"incentive_link","campaign_id":"","save_as":"incentive_link"}), vec![flookup("campaign_id","Campaign","incentive_campaigns",true), help(f("save_as","Save as","text"),"Use it in messages as {{incentive_link}}.")], next),
    ];
    json!({
        "groups": [
            {"key":"trigger","label":"Start when"},
            {"key":"logic","label":"Logic and timing"},
            {"key":"action","label":"Do this"}
        ],
        "types": types,
        "condition_kinds": [
            {"kind":"has_tag","label":"Has tag"},
            {"kind":"not_has_tag","label":"Doesn't have tag"},
            {"kind":"text","label":"Field text"},
            {"kind":"number","label":"Field number"},
            {"kind":"score_band","label":"Score band is"}
        ],
        "text_ops": [["equals","is"],["not_equals","is not"],["contains","contains"],["not_contains","doesn't contain"],["starts_with","starts with"],["is_empty","is empty"],["is_not_empty","is not empty"]],
        "num_ops": num_ops.iter().map(|(v,l)| json!([v,l])).collect::<Vec<_>>(),
    })
}
