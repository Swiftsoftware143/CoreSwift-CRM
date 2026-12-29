//! Storage. `FlowStore` is the trait; `MemoryStore` is used by tests and test
//! runs; `PgStore` (feature "postgres", see store_pg.rs) is for CoreSwift.
//! Every read takes the tenant, so one account can never see another's flows.

use async_trait::async_trait;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use uuid::Uuid;

use crate::model::*;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("not found")]
    NotFound,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("storage error: {0}")]
    Backend(String),
}

pub type StoreResult<T> = Result<T, StoreError>;

/// Result of claiming a step's idempotency key.
#[derive(Debug, Clone)]
pub enum StepClaim {
    /// First time: run the block.
    Fresh,
    /// An earlier try failed or crashed mid-way: run it again with the same key.
    Retry,
    /// Already done: reuse the recorded result, don't act again.
    Done(StepRecord),
}

/// Open runs whose flow is switched off are not returned as due; they continue
/// when the flow is switched back on.
pub const STALE_ACTIVE_MINUTES: i64 = 10;

#[async_trait]
pub trait FlowStore: Send + Sync {
    async fn insert_flow(&self, flow: &Flow) -> StoreResult<()>;
    async fn get_flow(&self, tenant: &str, id: Uuid) -> StoreResult<Flow>;
    /// Flows that aren't archived, newest first.
    async fn list_flows(&self, tenant: &str) -> StoreResult<Vec<Flow>>;
    /// Saves if `expected_revision` matches, then bumps the revision. Returns the saved flow.
    async fn save_flow(&self, flow: &Flow, expected_revision: i64) -> StoreResult<Flow>;
    async fn insert_version(&self, v: &FlowVersion) -> StoreResult<()>;
    async fn get_version(&self, tenant: &str, flow_id: Uuid, version: i32) -> StoreResult<FlowVersion>;
    async fn list_versions(&self, tenant: &str, flow_id: Uuid) -> StoreResult<Vec<FlowVersion>>;
    /// Published and switched-on flows whose live version has this trigger type.
    async fn live_flows_for_trigger(&self, tenant: &str, trigger_type: &str) -> StoreResult<Vec<Flow>>;
    /// Same across all tenants (used by the daily date-trigger pass).
    async fn live_flows_for_trigger_all(&self, trigger_type: &str) -> StoreResult<Vec<Flow>>;

    /// False when this contact already has an open run in this flow.
    async fn insert_enrollment(&self, e: &Enrollment) -> StoreResult<bool>;
    async fn get_enrollment(&self, id: Uuid) -> StoreResult<Enrollment>;
    async fn update_enrollment(&self, e: &Enrollment) -> StoreResult<()>;
    async fn last_enrollment(&self, tenant: &str, flow_id: Uuid, contact_id: &str) -> StoreResult<Option<Enrollment>>;
    async fn list_enrollments(&self, tenant: &str, flow_id: Uuid, limit: i64) -> StoreResult<Vec<Enrollment>>;
    /// Ends every open run of a flow (used when a flow is deleted).
    async fn exit_open_enrollments(&self, tenant: &str, flow_id: Uuid, now: DateTime<Utc>) -> StoreResult<u64>;
    /// Takes a short lease so two workers never move the same contact at once.
    async fn lease_enrollment(&self, id: Uuid, now: DateTime<Utc>, until: DateTime<Utc>) -> StoreResult<bool>;
    async fn release_enrollment(&self, id: Uuid) -> StoreResult<()>;
    async fn due_enrollments(&self, now: DateTime<Utc>, limit: i64) -> StoreResult<Vec<Uuid>>;

    async fn begin_step(&self, rec: &StepRecord) -> StoreResult<StepClaim>;
    async fn finish_step(&self, rec: &StepRecord) -> StoreResult<()>;
    async fn steps_for_enrollment(&self, tenant: &str, enrollment_id: Uuid) -> StoreResult<Vec<StepRecord>>;

    /// True the first time for this (flow, block, date); false after.
    async fn mark_date_run(&self, tenant: &str, flow_id: Uuid, node_id: &str, date: NaiveDate) -> StoreResult<bool>;

    async fn brand_profile(&self, tenant: &str) -> StoreResult<BrandProfile>;
    async fn save_brand_profile(&self, tenant: &str, profile: &BrandProfile) -> StoreResult<()>;
}

#[derive(Default)]
struct Mem {
    flows: HashMap<Uuid, Flow>,
    versions: HashMap<(Uuid, i32), FlowVersion>,
    trigger_types: HashMap<Uuid, Vec<String>>,
    enrollments: HashMap<Uuid, Enrollment>,
    leases: HashMap<Uuid, DateTime<Utc>>,
    steps: Vec<StepRecord>,
    date_runs: HashSet<(String, Uuid, String, NaiveDate)>,
    profiles: HashMap<String, BrandProfile>,
}

/// In-memory store. Good for tests, test runs and trying the screen locally.
#[derive(Default)]
pub struct MemoryStore {
    inner: Mutex<Mem>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Mem> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn live_for(m: &Mem, tenant: Option<&str>, trigger_type: &str) -> Vec<Flow> {
    m.flows
        .values()
        .filter(|f| tenant.map(|t| f.tenant_id == t).unwrap_or(true) && f.is_live())
        .filter(|f| m.trigger_types.get(&f.id).map(|t| t.iter().any(|x| x == trigger_type)).unwrap_or(false))
        .cloned()
        .collect()
}

#[async_trait]
impl FlowStore for MemoryStore {
    async fn insert_flow(&self, flow: &Flow) -> StoreResult<()> {
        self.lock().flows.insert(flow.id, flow.clone());
        Ok(())
    }
    async fn get_flow(&self, tenant: &str, id: Uuid) -> StoreResult<Flow> {
        self.lock().flows.get(&id).filter(|f| f.tenant_id == tenant).cloned().ok_or(StoreError::NotFound)
    }
    async fn list_flows(&self, tenant: &str) -> StoreResult<Vec<Flow>> {
        let mut v: Vec<Flow> = self.lock().flows.values().filter(|f| f.tenant_id == tenant && f.status != FlowStatus::Archived).cloned().collect();
        v.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(v)
    }
    async fn save_flow(&self, flow: &Flow, expected_revision: i64) -> StoreResult<Flow> {
        let mut m = self.lock();
        let cur = m.flows.get(&flow.id).filter(|f| f.tenant_id == flow.tenant_id).ok_or(StoreError::NotFound)?;
        if cur.revision != expected_revision {
            return Err(StoreError::Conflict("this automation was changed somewhere else".into()));
        }
        let mut saved = flow.clone();
        saved.revision = expected_revision + 1;
        saved.updated_at = Utc::now();
        m.flows.insert(saved.id, saved.clone());
        Ok(saved)
    }
    async fn insert_version(&self, v: &FlowVersion) -> StoreResult<()> {
        let mut m = self.lock();
        if m.versions.contains_key(&(v.flow_id, v.version)) {
            return Err(StoreError::Conflict("version exists".into()));
        }
        m.trigger_types.insert(v.flow_id, v.graph.trigger_types());
        m.versions.insert((v.flow_id, v.version), v.clone());
        Ok(())
    }
    async fn get_version(&self, tenant: &str, flow_id: Uuid, version: i32) -> StoreResult<FlowVersion> {
        self.lock().versions.get(&(flow_id, version)).filter(|v| v.tenant_id == tenant).cloned().ok_or(StoreError::NotFound)
    }
    async fn list_versions(&self, tenant: &str, flow_id: Uuid) -> StoreResult<Vec<FlowVersion>> {
        let mut v: Vec<FlowVersion> = self.lock().versions.values().filter(|v| v.flow_id == flow_id && v.tenant_id == tenant).cloned().collect();
        v.sort_by(|a, b| b.version.cmp(&a.version));
        Ok(v)
    }
    async fn live_flows_for_trigger(&self, tenant: &str, trigger_type: &str) -> StoreResult<Vec<Flow>> {
        Ok(live_for(&self.lock(), Some(tenant), trigger_type))
    }
    async fn live_flows_for_trigger_all(&self, trigger_type: &str) -> StoreResult<Vec<Flow>> {
        Ok(live_for(&self.lock(), None, trigger_type))
    }
    async fn insert_enrollment(&self, e: &Enrollment) -> StoreResult<bool> {
        let mut m = self.lock();
        if m.enrollments.values().any(|x| x.flow_id == e.flow_id && x.contact_id == e.contact_id && x.status.is_open()) {
            return Ok(false);
        }
        m.enrollments.insert(e.id, e.clone());
        Ok(true)
    }
    async fn get_enrollment(&self, id: Uuid) -> StoreResult<Enrollment> {
        self.lock().enrollments.get(&id).cloned().ok_or(StoreError::NotFound)
    }
    async fn update_enrollment(&self, e: &Enrollment) -> StoreResult<()> {
        let mut m = self.lock();
        if !m.enrollments.contains_key(&e.id) {
            return Err(StoreError::NotFound);
        }
        m.enrollments.insert(e.id, e.clone());
        Ok(())
    }
    async fn last_enrollment(&self, tenant: &str, flow_id: Uuid, contact_id: &str) -> StoreResult<Option<Enrollment>> {
        Ok(self
            .lock()
            .enrollments
            .values()
            .filter(|e| e.tenant_id == tenant && e.flow_id == flow_id && e.contact_id == contact_id)
            .max_by_key(|e| e.started_at)
            .cloned())
    }
    async fn list_enrollments(&self, tenant: &str, flow_id: Uuid, limit: i64) -> StoreResult<Vec<Enrollment>> {
        let mut v: Vec<Enrollment> = self.lock().enrollments.values().filter(|e| e.tenant_id == tenant && e.flow_id == flow_id).cloned().collect();
        v.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        v.truncate(limit.max(0) as usize);
        Ok(v)
    }
    async fn exit_open_enrollments(&self, tenant: &str, flow_id: Uuid, now: DateTime<Utc>) -> StoreResult<u64> {
        let mut m = self.lock();
        let mut n = 0;
        for e in m.enrollments.values_mut().filter(|e| e.tenant_id == tenant && e.flow_id == flow_id && e.status.is_open()) {
            e.status = EnrollmentStatus::Exited;
            e.last_error = Some("automation deleted".into());
            e.finished_at = Some(now);
            e.updated_at = now;
            n += 1;
        }
        Ok(n)
    }
    async fn lease_enrollment(&self, id: Uuid, now: DateTime<Utc>, until: DateTime<Utc>) -> StoreResult<bool> {
        let mut m = self.lock();
        if let Some(l) = m.leases.get(&id) {
            if *l > now {
                return Ok(false);
            }
        }
        m.leases.insert(id, until);
        Ok(true)
    }
    async fn release_enrollment(&self, id: Uuid) -> StoreResult<()> {
        self.lock().leases.remove(&id);
        Ok(())
    }
    async fn due_enrollments(&self, now: DateTime<Utc>, limit: i64) -> StoreResult<Vec<Uuid>> {
        let m = self.lock();
        let stale = now - Duration::minutes(STALE_ACTIVE_MINUTES);
        let mut v: Vec<&Enrollment> = m
            .enrollments
            .values()
            .filter(|e| match e.status {
                EnrollmentStatus::Waiting => e.wake_at.map(|w| w <= now).unwrap_or(true),
                EnrollmentStatus::Active => e.updated_at < stale,
                _ => false,
            })
            .filter(|e| m.leases.get(&e.id).map(|l| *l <= now).unwrap_or(true))
            .filter(|e| m.flows.get(&e.flow_id).map(|f| f.is_live()).unwrap_or(false))
            .collect();
        v.sort_by_key(|e| e.wake_at);
        Ok(v.into_iter().take(limit.max(0) as usize).map(|e| e.id).collect())
    }
    async fn begin_step(&self, rec: &StepRecord) -> StoreResult<StepClaim> {
        let mut m = self.lock();
        if let Some(existing) = m.steps.iter_mut().find(|s| s.idempotency_key == rec.idempotency_key) {
            return Ok(match existing.outcome {
                StepOutcome::Ok | StepOutcome::Skipped => StepClaim::Done(existing.clone()),
                _ => {
                    existing.outcome = StepOutcome::Running;
                    existing.started_at = rec.started_at;
                    StepClaim::Retry
                }
            });
        }
        m.steps.push(rec.clone());
        Ok(StepClaim::Fresh)
    }
    async fn finish_step(&self, rec: &StepRecord) -> StoreResult<()> {
        let mut m = self.lock();
        match m.steps.iter_mut().find(|s| s.idempotency_key == rec.idempotency_key) {
            Some(s) => *s = rec.clone(),
            None => m.steps.push(rec.clone()),
        }
        Ok(())
    }
    async fn steps_for_enrollment(&self, tenant: &str, enrollment_id: Uuid) -> StoreResult<Vec<StepRecord>> {
        Ok(self.lock().steps.iter().filter(|s| s.tenant_id == tenant && s.enrollment_id == enrollment_id).cloned().collect())
    }
    async fn mark_date_run(&self, tenant: &str, flow_id: Uuid, node_id: &str, date: NaiveDate) -> StoreResult<bool> {
        Ok(self.lock().date_runs.insert((tenant.to_string(), flow_id, node_id.to_string(), date)))
    }
    async fn brand_profile(&self, tenant: &str) -> StoreResult<BrandProfile> {
        Ok(self.lock().profiles.get(tenant).cloned().unwrap_or_default())
    }
    async fn save_brand_profile(&self, tenant: &str, profile: &BrandProfile) -> StoreResult<()> {
        self.lock().profiles.insert(tenant.to_string(), profile.clone());
        Ok(())
    }
}
