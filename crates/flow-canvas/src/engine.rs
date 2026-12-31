//! Executor: starts contacts on flows when events happen, moves them block by
//! block, pauses on waits, retries failed steps with the same idempotency key,
//! and writes an audit row for every block run.

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

use crate::host::*;
use crate::model::*;
use crate::nodes::*;
use crate::render;
use crate::store::{FlowStore, StepClaim, StoreError};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    /// Feature switch. On by default. Off = events are ignored and nothing advances.
    pub enabled: bool,
    /// Blocks one contact can pass in one go before yielding to others.
    pub max_steps_per_run: u32,
    /// Times one contact may enter the same block in one run (loop guard).
    pub max_visits_per_block: u32,
    /// Retries for a block that fails with a temporary error.
    pub max_retries: u32,
    pub lease_seconds: i64,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self { enabled: true, max_steps_per_run: 100, max_visits_per_block: 25, max_retries: 3, lease_seconds: 120 }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Host(#[from] HostError),
}

/// Something that happened in CoreSwift. Call `Engine::handle_event` from the
/// places where these happen (see INSTALL.md for the list).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TriggerEvent {
    ContactCreated { contact_id: String, #[serde(default)] source: Option<String> },
    TagAdded { contact_id: String, tag: String },
    FormSubmitted { contact_id: String, form_id: String, #[serde(default)] answers: Map<String, Value> },
    Booking {
        contact_id: String,
        calendar_id: String,
        event: BookingEvent,
        #[serde(default)]
        booking_id: Option<String>,
        #[serde(default)]
        starts_at: Option<DateTime<Utc>>,
    },
    DealStageChanged {
        contact_id: String,
        deal_id: String,
        pipeline_id: String,
        #[serde(default)]
        from_stage: Option<String>,
        to_stage: String,
    },
    LinkClicked { contact_id: String, link_id: String, #[serde(default)] url: Option<String> },
    ScoreBandChanged { contact_id: String, #[serde(default)] from: Option<String>, to: String },
}

impl TriggerEvent {
    pub fn trigger_type(&self) -> &'static str {
        match self {
            TriggerEvent::ContactCreated { .. } => "contact_created",
            TriggerEvent::TagAdded { .. } => "tag_added",
            TriggerEvent::FormSubmitted { .. } => "form_submitted",
            TriggerEvent::Booking { .. } => "booking",
            TriggerEvent::DealStageChanged { .. } => "deal_stage_changed",
            TriggerEvent::LinkClicked { .. } => "link_clicked",
            TriggerEvent::ScoreBandChanged { .. } => "score_band_changed",
        }
    }
    pub fn contact_id(&self) -> &str {
        match self {
            TriggerEvent::ContactCreated { contact_id, .. }
            | TriggerEvent::TagAdded { contact_id, .. }
            | TriggerEvent::FormSubmitted { contact_id, .. }
            | TriggerEvent::Booking { contact_id, .. }
            | TriggerEvent::DealStageChanged { contact_id, .. }
            | TriggerEvent::LinkClicked { contact_id, .. }
            | TriggerEvent::ScoreBandChanged { contact_id, .. } => contact_id,
        }
    }
    pub fn payload(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

fn opt_eq(want: &Option<String>, got: &str) -> bool {
    match want.as_deref().map(str::trim) {
        None | Some("") => true,
        Some(w) => w.eq_ignore_ascii_case(got),
    }
}

pub fn trigger_matches(kind: &NodeKind, ev: &TriggerEvent) -> bool {
    match (kind, ev) {
        (NodeKind::ContactCreated { source }, TriggerEvent::ContactCreated { source: s, .. }) => opt_eq(source, s.as_deref().unwrap_or("")),
        (NodeKind::TagAdded { tag }, TriggerEvent::TagAdded { tag: t, .. }) => tag.eq_ignore_ascii_case(t),
        (NodeKind::FormSubmitted { form_id }, TriggerEvent::FormSubmitted { form_id: f, .. }) => opt_eq(form_id, f),
        (NodeKind::Booking { calendar_id, event }, TriggerEvent::Booking { calendar_id: c, event: e, .. }) => opt_eq(calendar_id, c) && event == e,
        (NodeKind::DealStageChanged { pipeline_id, to_stage }, TriggerEvent::DealStageChanged { pipeline_id: p, to_stage: s, .. }) => opt_eq(pipeline_id, p) && opt_eq(to_stage, s),
        (NodeKind::LinkClicked { link_id }, TriggerEvent::LinkClicked { link_id: l, .. }) => opt_eq(link_id, l),
        (NodeKind::ScoreBandChanged { band }, TriggerEvent::ScoreBandChanged { to, .. }) => opt_eq(band, to),
        _ => false,
    }
}

pub fn eval_condition(c: &Condition, contact: &Contact, ctx: &Value) -> bool {
    match c {
        Condition::HasTag { tag } => contact.has_tag(tag),
        Condition::NotHasTag { tag } => !contact.has_tag(tag),
        Condition::ScoreBand { band } => contact.score_band.as_deref().map(|b| b.eq_ignore_ascii_case(band)).unwrap_or(false),
        Condition::Text { value_ref, op, value } => {
            let got = render::resolve(value_ref, contact, ctx).map(|v| render::as_text(&v)).unwrap_or_default();
            let (g, w) = (got.trim().to_lowercase(), value.trim().to_lowercase());
            match op {
                TextOp::Equals => g == w,
                TextOp::NotEquals => g != w,
                TextOp::Contains => g.contains(&w),
                TextOp::NotContains => !g.contains(&w),
                TextOp::StartsWith => g.starts_with(&w),
                TextOp::IsEmpty => g.is_empty(),
                TextOp::IsNotEmpty => !g.is_empty(),
            }
        }
        Condition::Number { value_ref, op, value } => render::resolve(value_ref, contact, ctx).and_then(|v| render::as_number(&v)).map(|n| op.test(n, *value)).unwrap_or(false),
    }
}

/// Stable 64-bit hash (FNV-1a), so a random split gives the same answer on a retry.
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn pick_split(branches: &[SplitBranch], seed: &str) -> Option<String> {
    let total: u64 = branches.iter().map(|b| b.weight as u64).sum();
    if total == 0 {
        return None;
    }
    let mut roll = fnv(seed) % total;
    for b in branches {
        if roll < b.weight as u64 {
            return Some(b.port.clone());
        }
        roll -= b.weight as u64;
    }
    branches.last().map(|b| b.port.clone())
}

fn parse_tz(name: Option<&str>) -> Option<chrono_tz::Tz> {
    name.filter(|s| !s.trim().is_empty()).and_then(|s| s.parse().ok())
}

/// Next moment at or after `now` that falls inside the window. None when `now` is inside.
pub fn next_window_start(now: DateTime<Utc>, tz: chrono_tz::Tz, days: &[u8], start: &str, end: &str) -> Option<DateTime<Utc>> {
    let (Ok(s), Ok(e)) = (NaiveTime::parse_from_str(start, "%H:%M"), NaiveTime::parse_from_str(end, "%H:%M")) else {
        return None;
    };
    let local = now.with_timezone(&tz);
    let wd = |d: chrono::NaiveDate| chrono::Datelike::weekday(&d).num_days_from_monday() as u8;
    let t = local.time();
    if days.contains(&wd(local.date_naive())) && t >= s && t < e {
        return None;
    }
    for add in 0..8 {
        let date = local.date_naive() + Duration::days(add);
        if !days.contains(&wd(date)) {
            continue;
        }
        if let Some(cand) = tz.from_local_datetime(&date.and_time(s)).earliest() {
            if cand > local {
                return Some(cand.with_timezone(&Utc));
            }
        }
    }
    None
}

pub fn parse_datetime(v: &Value) -> Option<DateTime<Utc>> {
    let s = v.as_str()?;
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(Utc.from_utc_datetime(&d.and_hms_opt(9, 0, 0)?));
    }
    None
}

/// What one block did.
#[derive(Debug, Clone)]
pub struct StepResult {
    pub outcome: StepOutcome,
    pub port: Option<String>,
    pub wait_until: Option<DateTime<Utc>>,
    pub summary: String,
    pub data: Value,
    pub set_vars: Map<String, Value>,
}

impl StepResult {
    fn ok(port: &str, summary: impl Into<String>) -> Self {
        Self { outcome: StepOutcome::Ok, port: Some(port.into()), wait_until: None, summary: summary.into(), data: Value::Null, set_vars: Map::new() }
    }
    fn end(summary: impl Into<String>) -> Self {
        Self { outcome: StepOutcome::Ok, port: None, wait_until: None, summary: summary.into(), data: Value::Null, set_vars: Map::new() }
    }
    fn skip(summary: impl Into<String>) -> Self {
        Self { outcome: StepOutcome::Skipped, port: Some("next".into()), wait_until: None, summary: summary.into(), data: Value::Null, set_vars: Map::new() }
    }
    fn wait(until: DateTime<Utc>, summary: impl Into<String>) -> Self {
        Self { outcome: StepOutcome::Ok, port: Some("next".into()), wait_until: Some(until), summary: summary.into(), data: Value::Null, set_vars: Map::new() }
    }
    fn defer(until: DateTime<Utc>, summary: impl Into<String>) -> Self {
        Self { outcome: StepOutcome::Deferred, port: None, wait_until: Some(until), summary: summary.into(), data: Value::Null, set_vars: Map::new() }
    }
    fn with_data(mut self, d: Value) -> Self {
        self.data = d;
        self
    }
    fn detail(&self) -> Value {
        json!({ "summary": self.summary, "data": self.data, "set_vars": self.set_vars })
    }
    fn from_record(r: &StepRecord) -> Self {
        Self {
            outcome: r.outcome,
            port: r.port.clone(),
            wait_until: r.wait_until,
            summary: r.detail.get("summary").and_then(|s| s.as_str()).unwrap_or("").to_string(),
            data: r.detail.get("data").cloned().unwrap_or(Value::Null),
            set_vars: r.detail.get("set_vars").and_then(|v| v.as_object()).cloned().unwrap_or_default(),
        }
    }
}

pub struct Engine {
    pub store: Arc<dyn FlowStore>,
    pub int: Integrations,
    pub cfg: EngineConfig,
}

impl Engine {
    pub fn new(store: Arc<dyn FlowStore>, int: Integrations, cfg: EngineConfig) -> Self {
        Self { store, int, cfg }
    }

    fn now(&self) -> DateTime<Utc> {
        self.int.clock.now()
    }

    /// Call when something happens in CoreSwift. Starts the contact on every
    /// published, switched-on flow whose start block matches. Returns the new run ids.
    /// Runs start within one worker tick (or call `advance` on each id to run inline).
    pub async fn handle_event(&self, tenant: &str, event: &TriggerEvent) -> Result<Vec<Uuid>, EngineError> {
        if !self.cfg.enabled {
            return Ok(vec![]);
        }
        let mut started = vec![];
        // AN UNRELEASED IMPORT HOLDS ITS CONTACTS (importer INSTALL.md "Keep automations quiet"):
        // an event that names a held contact starts nothing on the canvas.
        if self.int.crm.contact_on_hold(tenant, event.contact_id()).await {
            return Ok(started);
        }
        for flow in self.store.live_flows_for_trigger(tenant, event.trigger_type()).await? {
            let Some(vnum) = flow.published_version else { continue };
            let version = self.store.get_version(tenant, flow.id, vnum).await?;
            let start = version.graph.triggers().find(|n| trigger_matches(&n.config, event)).map(|n| n.id.clone());
            if let Some(start) = start {
                if let Some(id) = self.enroll(&flow, &version, event.contact_id(), &start, event.payload()).await? {
                    started.push(id);
                }
            }
        }
        Ok(started)
    }

    /// Starts one contact at one start block, following the flow's re-entry rules.
    pub async fn enroll(&self, flow: &Flow, version: &FlowVersion, contact_id: &str, start: &str, payload: Value) -> Result<Option<Uuid>, EngineError> {
        let now = self.now();
        if let Some(last) = self.store.last_enrollment(&flow.tenant_id, flow.id, contact_id).await? {
            if last.status.is_open() || !version.settings.allow_reentry {
                return Ok(None);
            }
            if let Some(h) = version.settings.reentry_cooldown_hours {
                if last.started_at + Duration::hours(h as i64) > now {
                    return Ok(None);
                }
            }
        }
        let e = Enrollment::new(&flow.tenant_id, flow.id, version.version, contact_id, start, payload, now);
        Ok(if self.store.insert_enrollment(&e).await? { Some(e.id) } else { None })
    }

    /// Starts contacts by hand. The flow needs a "Started by hand" block and must be on.
    pub async fn enroll_manual(&self, tenant: &str, flow_id: Uuid, contact_ids: &[String], payload: Value) -> Result<Vec<Uuid>, EngineError> {
        let flow = self.store.get_flow(tenant, flow_id).await?;
        if !flow.is_live() {
            return Err(EngineError::Invalid("Publish this automation and turn it on before adding contacts.".into()));
        }
        let version = self.store.get_version(tenant, flow.id, flow.published_version.unwrap_or(0)).await?;
        let start = version
            .graph
            .triggers()
            .find(|n| matches!(n.config, NodeKind::Manual {}))
            .map(|n| n.id.clone())
            .ok_or_else(|| EngineError::Invalid("Add a \"Started by hand\" block to add contacts yourself.".into()))?;
        let mut out = vec![];
        for c in contact_ids {
            if self.int.crm.contact(tenant, c).await?.is_none() {
                continue;
            }
            let mut ev = json!({"type": "manual"});
            if let (Some(o), Some(extra)) = (ev.as_object_mut(), payload.as_object()) {
                for (k, v) in extra {
                    o.entry(k.clone()).or_insert(v.clone());
                }
            }
            if let Some(id) = self.enroll(&flow, &version, c, &start, ev).await? {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// Moves every run that is due. Call on a timer (see `spawn_worker`).
    pub async fn tick(&self, limit: i64) -> Result<usize, EngineError> {
        if !self.cfg.enabled {
            return Ok(0);
        }
        let ids = self.store.due_enrollments(self.now(), limit).await?;
        let n = ids.len();
        for id in ids {
            if let Err(err) = self.advance(id).await {
                tracing::warn!(enrollment = %id, error = %err, "flow-canvas: advance failed");
            }
        }
        Ok(n)
    }

    /// Daily start for "Date reached" blocks. Safe to call every hour: each
    /// block runs once per day, after its hour in the business's time zone.
    pub async fn run_date_triggers(&self) -> Result<usize, EngineError> {
        if !self.cfg.enabled {
            return Ok(0);
        }
        let now = self.now();
        let mut started = 0;
        for flow in self.store.live_flows_for_trigger_all("date_reached").await? {
            let Some(vnum) = flow.published_version else { continue };
            let version = self.store.get_version(&flow.tenant_id, flow.id, vnum).await?;
            let tz = parse_tz(self.int.crm.tenant_timezone(&flow.tenant_id).await.ok().flatten().as_deref()).unwrap_or(chrono_tz::UTC);
            let local = now.with_timezone(&tz);
            for node in version.graph.triggers() {
                let NodeKind::DateReached { field, offset_days, at_hour, yearly } = &node.config else { continue };
                if (chrono::Timelike::hour(&local) as u8) < *at_hour {
                    continue;
                }
                let today = local.date_naive();
                if !self.store.mark_date_run(&flow.tenant_id, flow.id, &node.id, today).await? {
                    continue;
                }
                let target = today - Duration::days(*offset_days as i64);
                let contacts = self.int.crm.contacts_with_date(&flow.tenant_id, field, target, *yearly).await?;
                for c in contacts {
                    // A contact an unreleased import brought in waits for "Allow automations".
                    if self.int.crm.contact_on_hold(&flow.tenant_id, &c).await {
                        continue;
                    }
                    let payload = json!({"type": "date_reached", "field": field, "date": target.to_string()});
                    if self.enroll(&flow, &version, &c, &node.id, payload).await?.is_some() {
                        started += 1;
                    }
                }
            }
        }
        Ok(started)
    }

    /// Runs `tick` every `every`, and the date pass every hour. Returns the task handle.
    pub fn spawn_worker(self: Arc<Self>, every: std::time::Duration) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut last_date_pass: Option<DateTime<Utc>> = None;
            let mut interval = tokio::time::interval(every);
            loop {
                interval.tick().await;
                if let Err(e) = self.tick(200).await {
                    tracing::warn!(error = %e, "flow-canvas: tick failed");
                }
                let now = self.now();
                if last_date_pass.map(|t| now - t >= Duration::hours(1)).unwrap_or(true) {
                    last_date_pass = Some(now);
                    if let Err(e) = self.run_date_triggers().await {
                        tracing::warn!(error = %e, "flow-canvas: date triggers failed");
                    }
                }
            }
        })
    }

    /// Moves one run as far as it can go now. Safe to call twice: a lease stops
    /// two workers at once, and finished steps are never repeated.
    pub async fn advance(&self, id: Uuid) -> Result<Enrollment, EngineError> {
        let now = self.now();
        if !self.store.lease_enrollment(id, now, now + Duration::seconds(self.cfg.lease_seconds)).await? {
            return Ok(self.store.get_enrollment(id).await?);
        }
        let result = self.advance_leased(id).await;
        let _ = self.store.release_enrollment(id).await;
        result
    }

    async fn advance_leased(&self, id: Uuid) -> Result<Enrollment, EngineError> {
        let mut e = self.store.get_enrollment(id).await?;
        if !e.status.is_open() {
            return Ok(e);
        }
        let flow = self.store.get_flow(&e.tenant_id, e.flow_id).await?;
        if !flow.is_live() || !self.cfg.enabled {
            return Ok(e); // paused while the flow is off
        }
        let now = self.now();
        if e.status == EnrollmentStatus::Waiting && e.wake_at.map(|w| w > now).unwrap_or(false) {
            return Ok(e);
        }
        let version = self.store.get_version(&e.tenant_id, e.flow_id, e.version).await?;
        let graph = &version.graph;

        let Some(mut contact) = self.int.crm.contact(&e.tenant_id, &e.contact_id).await? else {
            return self.finish(e, EnrollmentStatus::Exited, Some("contact no longer exists".into())).await;
        };

        e.status = EnrollmentStatus::Active;
        e.wake_at = None;
        e.updated_at = now;
        self.store.update_enrollment(&e).await?;

        let mut steps = 0;
        loop {
            if steps >= self.cfg.max_steps_per_run {
                e.status = EnrollmentStatus::Waiting;
                e.wake_at = Some(self.now());
                break;
            }
            let Some(node_id) = e.cursor.clone() else {
                return self.finish(e, EnrollmentStatus::Completed, None).await;
            };
            let Some(node) = graph.node(&node_id) else {
                return self.finish(e, EnrollmentStatus::Failed, Some(format!("block {node_id} is missing from this version"))).await;
            };
            if let Some(t) = version.settings.exit_on_tags.iter().find(|t| contact.has_tag(t)) {
                return self.finish(e, EnrollmentStatus::Exited, Some(format!("contact got the exit tag \"{t}\""))).await;
            }

            let key = format!("{}:{}:{}", e.id, node_id, e.cursor_visit);
            let mut rec = StepRecord {
                idempotency_key: key.clone(),
                tenant_id: e.tenant_id.clone(),
                enrollment_id: e.id,
                flow_id: e.flow_id,
                node_id: node_id.clone(),
                node_type: node.config.type_name().to_string(),
                outcome: StepOutcome::Running,
                port: None,
                wait_until: None,
                detail: Value::Null,
                started_at: self.now(),
                finished_at: None,
            };
            let claim = self.store.begin_step(&rec).await?;
            let res = match &claim {
                StepClaim::Done(prev) => Ok(StepResult::from_record(prev)),
                StepClaim::Fresh | StepClaim::Retry => self.execute(&e, node, &mut contact, &key).await,
            };
            steps += 1;

            match res {
                Ok(r) => {
                    if !matches!(claim, StepClaim::Done(_)) {
                        rec.outcome = r.outcome;
                        rec.port = r.port.clone();
                        rec.wait_until = r.wait_until;
                        rec.detail = r.detail();
                        rec.finished_at = Some(self.now());
                        self.store.finish_step(&rec).await?;
                    }
                    for (k, v) in &r.set_vars {
                        e.set_var(k, v.clone());
                    }
                    e.last_error = None;
                    if r.outcome == StepOutcome::Deferred {
                        e.status = EnrollmentStatus::Waiting;
                        e.wake_at = r.wait_until;
                        break;
                    }
                    e.attempts = 0;
                    if !self.move_on(&mut e, graph, &node_id, r.port.as_deref()) {
                        return self
                            .finish(e, EnrollmentStatus::Failed, Some(format!("stopped: a contact entered \"{node_id}\" more than {} times", self.cfg.max_visits_per_block)))
                            .await;
                    }
                    if let Some(w) = r.wait_until {
                        if w > self.now() && e.cursor.is_some() {
                            e.status = EnrollmentStatus::Waiting;
                            e.wake_at = Some(w);
                            break;
                        }
                    }
                }
                Err(err) => {
                    rec.outcome = StepOutcome::Failed;
                    rec.detail = json!({ "summary": err.message, "retryable": err.retryable, "attempt": e.attempts + 1 });
                    rec.finished_at = Some(self.now());
                    self.store.finish_step(&rec).await?;
                    e.last_error = Some(err.message.clone());
                    if err.retryable && e.attempts < self.cfg.max_retries {
                        e.attempts += 1;
                        let backoff = [5i64, 30, 120, 360][(e.attempts as usize - 1).min(3)];
                        e.status = EnrollmentStatus::Waiting;
                        e.wake_at = Some(self.now() + Duration::minutes(backoff));
                        break;
                    }
                    if version.settings.on_error == OnError::Skip {
                        e.attempts = 0;
                        let port = node.config.ports().into_iter().next();
                        if !self.move_on(&mut e, graph, &node_id, port.as_deref()) {
                            return self.finish(e, EnrollmentStatus::Failed, Some("loop limit reached".into())).await;
                        }
                        continue;
                    }
                    return self.finish(e, EnrollmentStatus::Failed, Some(err.message)).await;
                }
            }
            e.updated_at = self.now();
            self.store.update_enrollment(&e).await?;
        }
        e.updated_at = self.now();
        self.store.update_enrollment(&e).await?;
        Ok(e)
    }

    /// Follows the line out of `port`. False when the loop guard trips.
    fn move_on(&self, e: &mut Enrollment, graph: &Graph, from: &str, port: Option<&str>) -> bool {
        let next = port.and_then(|p| graph.edge_from(from, p)).map(|edge| edge.to.clone());
        match next {
            None => {
                e.cursor = None;
                true
            }
            Some(to) => {
                let v = e.visits.entry(to.clone()).or_insert(0);
                *v += 1;
                if *v > self.cfg.max_visits_per_block {
                    return false;
                }
                e.cursor_visit = *v;
                e.cursor = Some(to);
                true
            }
        }
    }

    async fn finish(&self, mut e: Enrollment, status: EnrollmentStatus, reason: Option<String>) -> Result<Enrollment, EngineError> {
        let now = self.now();
        e.status = status;
        e.cursor = if status == EnrollmentStatus::Completed { None } else { e.cursor };
        e.wake_at = None;
        e.finished_at = Some(now);
        e.updated_at = now;
        if reason.is_some() {
            e.last_error = reason;
        }
        self.store.update_enrollment(&e).await?;
        Ok(e)
    }

    async fn calendar_links(&self, tenant: &str, texts: &[&str]) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for t in texts {
            for id in render::calendar_ids(t) {
                if out.contains_key(&id) {
                    continue;
                }
                if let Ok(Some(link)) = self.int.crm.calendar_link(tenant, &id).await {
                    out.insert(id, link);
                }
            }
        }
        out
    }

    async fn cap(&self, tenant: &str, contact: &Contact, channel: Channel, marketing: bool) -> HostResult<Option<StepResult>> {
        Ok(match self.int.crm.message_cap(tenant, &contact.id, channel, marketing).await? {
            CapDecision::Allow => None,
            CapDecision::DeferUntil(t) => Some(StepResult::defer(t, "Held back by the message limit; tries again later")),
            CapDecision::Skip(why) => Some(StepResult::skip(format!("Not sent: {why}"))),
        })
    }

    /// Runs one block. Every outside effect carries `key` as its idempotency key.
    pub async fn execute(&self, e: &Enrollment, node: &Node, contact: &mut Contact, key: &str) -> HostResult<StepResult> {
        let t = e.tenant_id.as_str();
        let ctx = &e.context;
        let now = self.now();
        let crm = &self.int.crm;
        Ok(match &node.config {
            k if k.is_trigger() => StepResult::ok("next", format!("Started by {}", k.type_name().replace('_', " "))),

            NodeKind::IfElse { mode, conditions } => {
                let hit = match mode {
                    MatchMode::All => conditions.iter().all(|c| eval_condition(c, contact, ctx)),
                    MatchMode::Any => conditions.iter().any(|c| eval_condition(c, contact, ctx)),
                };
                StepResult::ok(if hit { "yes" } else { "no" }, if hit { "Conditions matched" } else { "Conditions didn't match" })
            }
            NodeKind::AnswerMatch { value_ref, options } => {
                let got = render::resolve(value_ref, contact, ctx).map(|v| render::as_text(&v)).unwrap_or_default();
                let g = got.trim().to_lowercase();
                let hit = options.iter().find(|o| {
                    o.matches.iter().map(|m| m.trim().to_lowercase()).filter(|m| !m.is_empty()).any(|m| if o.contains { g.contains(&m) } else { g == m })
                });
                match hit {
                    Some(o) => StepResult::ok(&o.port, format!("Answer \"{got}\" matched {}", if o.label.is_empty() { &o.port } else { &o.label })),
                    None => StepResult::ok("other", format!("Answer \"{got}\" matched no branch")),
                }
            }
            NodeKind::Meaning { value_ref, question, labels } => {
                let text = render::resolve(value_ref, contact, ctx).map(|v| render::as_text(&v)).unwrap_or_default();
                let picked = match self.int.ai.classify(t, &text, question, labels).await {
                    Ok(p) => p,
                    Err(err) => {
                        tracing::warn!(error = %err, "flow-canvas: AI branch failed, using unsure");
                        None
                    }
                };
                match picked {
                    Some(p) => StepResult::ok(&p, format!("AI picked {p}")),
                    None => StepResult::ok("unsure", "AI wasn't sure, or AI is off"),
                }
            }
            NodeKind::NumberCompare { value_ref, op, value } => {
                let n = render::resolve(value_ref, contact, ctx).and_then(|v| render::as_number(&v));
                let hit = n.map(|n| op.test(n, *value)).unwrap_or(false);
                StepResult::ok(if hit { "yes" } else { "no" }, format!("{value_ref} = {}", n.map(|n| n.to_string()).unwrap_or_else(|| "empty".into())))
            }
            NodeKind::RandomSplit { branches } => match pick_split(branches, &format!("{}:{}", e.id, node.id)) {
                Some(p) => StepResult::ok(&p, format!("Split chose {p}")),
                None => StepResult::end("Split has no branches"),
            },
            NodeKind::Wait { amount, unit } => {
                let until = now + Duration::seconds(*amount as i64 * unit.seconds());
                StepResult::wait(until, format!("Waiting {amount} {unit:?}").to_lowercase())
            }
            NodeKind::WaitUntil { value_ref, offset_minutes } => match render::resolve(value_ref, contact, ctx).as_ref().and_then(parse_datetime) {
                Some(dt) => {
                    let until = dt + Duration::minutes(*offset_minutes);
                    if until <= now {
                        StepResult::ok("next", "That time has already passed, so it went straight on")
                    } else {
                        StepResult::wait(until, format!("Waiting until {}", until.to_rfc3339()))
                    }
                }
                None => StepResult::ok("next", format!("No date in {value_ref}, so it went straight on")),
            },
            NodeKind::TimeWindow { days, start, end, timezone } => {
                let tenant_tz = crm.tenant_timezone(t).await.ok().flatten();
                let tz = parse_tz(timezone.as_deref()).or_else(|| parse_tz(contact.timezone.as_deref())).or_else(|| parse_tz(tenant_tz.as_deref())).unwrap_or(chrono_tz::UTC);
                match next_window_start(now, tz, days, start, end) {
                    None => StepResult::ok("next", "Inside the time window"),
                    Some(at) => StepResult::wait(at, format!("Holding until {}", at.to_rfc3339())),
                }
            }
            NodeKind::End { reason } => StepResult::end(reason.clone().unwrap_or_else(|| "Ended".into())),

            NodeKind::SendEmail { subject, body, from_name, template_id, marketing } => {
                if contact.email.as_deref().map(str::trim).unwrap_or("").is_empty() {
                    return Ok(StepResult::skip("Not sent: no email address"));
                }
                if *marketing && contact.email_opted_out {
                    return Ok(StepResult::skip("Not sent: unsubscribed from marketing email"));
                }
                if let Some(r) = self.cap(t, contact, Channel::Email, *marketing).await? {
                    return Ok(r);
                }
                let links = self.calendar_links(t, &[subject, body]).await;
                let req = EmailRequest {
                    contact_id: contact.id.clone(),
                    subject: render::render(subject, contact, ctx, &links),
                    body: render::render(body, contact, ctx, &links),
                    from_name: from_name.clone(),
                    template_id: template_id.clone().filter(|s| !s.trim().is_empty()),
                    marketing: *marketing,
                    idempotency_key: key.to_string(),
                };
                let subj = req.subject.clone();
                let id = crm.send_email(t, req).await?;
                StepResult::ok("next", format!("Email sent: {subj}")).with_data(json!({ "message_id": id }))
            }
            NodeKind::AddTag { tag } => {
                crm.add_tag(t, &contact.id, tag).await?;
                if !contact.has_tag(tag) {
                    contact.tags.push(tag.clone());
                }
                StepResult::ok("next", format!("Tag added: {tag}"))
            }
            NodeKind::RemoveTag { tag } => {
                crm.remove_tag(t, &contact.id, tag).await?;
                contact.tags.retain(|x| !x.eq_ignore_ascii_case(tag));
                StepResult::ok("next", format!("Tag removed: {tag}"))
            }
            NodeKind::UpdateField { field, value } => {
                let links = self.calendar_links(t, &[value]).await;
                let v = render::render(value, contact, ctx, &links);
                crm.set_field(t, &contact.id, field, &v).await?;
                contact.fields.insert(field.clone(), Value::String(v.clone()));
                StepResult::ok("next", format!("{field} set to \"{v}\""))
            }
            NodeKind::MoveDealStage { pipeline_id, stage_id } => {
                crm.move_deal_stage(t, &contact.id, pipeline_id, stage_id).await?;
                StepResult::ok("next", "Deal moved")
            }
            NodeKind::CreateTask { title, due_in_hours, assign_to } => {
                let links = HashMap::new();
                let req = TaskRequest {
                    contact_id: contact.id.clone(),
                    title: render::render(title, contact, ctx, &links),
                    due_at: due_in_hours.map(|h| now + Duration::hours(h as i64)),
                    assign_to: assign_to.clone().filter(|s| !s.trim().is_empty()).or_else(|| contact.owner_id.clone()),
                    idempotency_key: key.to_string(),
                };
                let id = crm.create_task(t, req).await?;
                StepResult::ok("next", "Task created").with_data(json!({ "task_id": id }))
            }
            NodeKind::AssignOwner { mode, user_id, group_id, only_if_unassigned } => {
                if *only_if_unassigned && contact.owner_id.is_some() {
                    return Ok(StepResult::skip("Already has an owner"));
                }
                let owner = match mode {
                    AssignMode::Fixed => crm.assign_owner(t, &contact.id, user_id.as_deref(), None).await?,
                    AssignMode::RoundRobin => crm.assign_owner(t, &contact.id, None, group_id.as_deref()).await?,
                };
                contact.owner_id = Some(owner.clone());
                StepResult::ok("next", "Owner assigned").with_data(json!({ "owner_id": owner }))
            }
            NodeKind::NotifyTeam { message, notify_owner, user_ids } => {
                let mut to = user_ids.clone();
                if *notify_owner {
                    if let Some(o) = &contact.owner_id {
                        to.push(o.clone());
                    }
                }
                to.sort();
                to.dedup();
                if to.is_empty() {
                    return Ok(StepResult::skip("Nobody to notify (no owner yet)"));
                }
                let links = self.calendar_links(t, &[message]).await;
                crm.notify(t, &to, &contact.id, &render::render(message, contact, ctx, &links)).await?;
                StepResult::ok("next", format!("Notified {} people", to.len()))
            }
            NodeKind::Webhook { url, method, body } => {
                crate::validate::check_https_url(url).map_err(HostError::fatal)?;
                let links = HashMap::new();
                let body = match body.as_deref().filter(|b| !b.trim().is_empty()) {
                    Some(b) => render::render_json(b, contact, ctx, &links),
                    None => json!({ "contact": contact, "event": ctx.get("event"), "vars": ctx.get("vars") }).to_string(),
                };
                let status = self
                    .int
                    .webhooks
                    .call(t, WebhookRequest { url: url.clone(), method: method.to_ascii_uppercase(), body, idempotency_key: key.to_string() })
                    .await?;
                if status >= 500 || status == 429 {
                    return Err(HostError::retryable(format!("Webhook answered {status}")));
                }
                if status >= 400 {
                    return Err(HostError::fatal(format!("Webhook answered {status}")));
                }
                StepResult::ok("next", format!("Webhook answered {status}"))
            }
            NodeKind::RespondrMessage { channel, message, marketing } => {
                if contact.phone.as_deref().map(str::trim).unwrap_or("").is_empty() {
                    return Ok(StepResult::skip("Not sent: no phone number"));
                }
                let ch = if *channel == RespondrChannel::Sms { Channel::Sms } else { Channel::Voice };
                if let Some(r) = self.cap(t, contact, ch, *marketing).await? {
                    return Ok(r);
                }
                let links = self.calendar_links(t, &[message]).await;
                let req = RespondrRequest {
                    contact_id: contact.id.clone(),
                    phone: contact.phone.clone(),
                    channel: channel.as_str().into(),
                    message: render::render(message, contact, ctx, &links),
                    marketing: *marketing,
                    idempotency_key: key.to_string(),
                };
                let id = self.int.respondr.hand_off(t, req).await?;
                StepResult::ok("next", format!("Handed to MissedCall Respondr ({})", channel.as_str())).with_data(json!({ "respondr_id": id }))
            }
            NodeKind::AgentHandoff { agent_id, instructions } => {
                let links = self.calendar_links(t, &[instructions]).await;
                let req = AgentRequest {
                    contact_id: contact.id.clone(),
                    agent_id: agent_id.clone(),
                    instructions: render::render(instructions, contact, ctx, &links),
                    context: ctx.clone(),
                    idempotency_key: key.to_string(),
                };
                let id = self.int.agents.hand_off(t, req).await?;
                StepResult::ok("next", "Handed to the AI agent").with_data(json!({ "agent_session": id }))
            }
            NodeKind::IncentiveLink { campaign_id, campaign_name, save_as } => {
                let link = self.int.incentives.campaign_link(t, campaign_id, &contact.id).await?;
                let mut r = StepResult::ok("next", format!("Incentive link ready ({})", campaign_name.clone().unwrap_or_else(|| campaign_id.clone())));
                r.set_vars.insert(save_as.clone(), Value::String(link));
                r
            }
            other => StepResult::skip(format!("Block type {} does nothing here", other.type_name())),
        })
    }
}
