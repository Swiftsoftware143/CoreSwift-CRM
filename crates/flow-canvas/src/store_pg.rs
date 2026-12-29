//! Postgres storage (sqlx, runtime queries, so it builds without a database).
//! Run migrations/0001_flow_canvas.sql with CoreSwift's migrations first.

use async_trait::async_trait;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde_json::Value;
use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row;
use uuid::Uuid;

use crate::model::*;
use crate::store::{FlowStore, StepClaim, StoreError, StoreResult, STALE_ACTIVE_MINUTES};

#[derive(Clone)]
pub struct PgStore {
    pub pool: PgPool,
}

impl PgStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    /// Runs the add-on's migration (handy for tests; in CoreSwift use its own migration runner).
    pub async fn migrate(&self) -> StoreResult<()> {
        sqlx::raw_sql(include_str!("../migrations/0001_flow_canvas.sql")).execute(&self.pool).await.map_err(be)?;
        Ok(())
    }
}

fn be(e: sqlx::Error) -> StoreError {
    match e {
        sqlx::Error::RowNotFound => StoreError::NotFound,
        other => StoreError::Backend(other.to_string()),
    }
}

fn j<T: serde::de::DeserializeOwned + Default>(v: Value) -> T {
    serde_json::from_value(v).unwrap_or_default()
}

const FLOW_COLS: &str = "id, tenant_id, name, automation_type, description, status, enabled, draft, settings, revision, published_version, legacy_rule_id, template_key, created_by, created_at, updated_at";

fn flow_row(r: &PgRow) -> StoreResult<Flow> {
    Ok(Flow {
        id: r.try_get("id").map_err(be)?,
        tenant_id: r.try_get("tenant_id").map_err(be)?,
        name: r.try_get("name").map_err(be)?,
        automation_type: r.try_get("automation_type").map_err(be)?,
        description: r.try_get("description").map_err(be)?,
        status: FlowStatus::parse(&r.try_get::<String, _>("status").map_err(be)?),
        enabled: r.try_get("enabled").map_err(be)?,
        draft: j(r.try_get("draft").map_err(be)?),
        settings: j(r.try_get("settings").map_err(be)?),
        revision: r.try_get("revision").map_err(be)?,
        published_version: r.try_get("published_version").map_err(be)?,
        legacy_rule_id: r.try_get("legacy_rule_id").map_err(be)?,
        template_key: r.try_get("template_key").map_err(be)?,
        created_by: r.try_get("created_by").map_err(be)?,
        created_at: r.try_get("created_at").map_err(be)?,
        updated_at: r.try_get("updated_at").map_err(be)?,
    })
}

fn version_row(r: &PgRow) -> StoreResult<FlowVersion> {
    Ok(FlowVersion {
        flow_id: r.try_get("flow_id").map_err(be)?,
        tenant_id: r.try_get("tenant_id").map_err(be)?,
        version: r.try_get("version").map_err(be)?,
        graph: j(r.try_get("graph").map_err(be)?),
        settings: j(r.try_get("settings").map_err(be)?),
        published_by: r.try_get("published_by").map_err(be)?,
        published_at: r.try_get("published_at").map_err(be)?,
    })
}

const ENR_COLS: &str = "id, tenant_id, flow_id, version, contact_id, status, cursor_node, cursor_visit, visits, context, wake_at, attempts, last_error, started_at, updated_at, finished_at";

fn enr_row(r: &PgRow) -> StoreResult<Enrollment> {
    Ok(Enrollment {
        id: r.try_get("id").map_err(be)?,
        tenant_id: r.try_get("tenant_id").map_err(be)?,
        flow_id: r.try_get("flow_id").map_err(be)?,
        version: r.try_get("version").map_err(be)?,
        contact_id: r.try_get("contact_id").map_err(be)?,
        status: EnrollmentStatus::parse(&r.try_get::<String, _>("status").map_err(be)?),
        cursor: r.try_get("cursor_node").map_err(be)?,
        cursor_visit: r.try_get::<i32, _>("cursor_visit").map_err(be)?.max(0) as u32,
        visits: j(r.try_get("visits").map_err(be)?),
        context: r.try_get("context").map_err(be)?,
        wake_at: r.try_get("wake_at").map_err(be)?,
        attempts: r.try_get::<i32, _>("attempts").map_err(be)?.max(0) as u32,
        last_error: r.try_get("last_error").map_err(be)?,
        started_at: r.try_get("started_at").map_err(be)?,
        updated_at: r.try_get("updated_at").map_err(be)?,
        finished_at: r.try_get("finished_at").map_err(be)?,
    })
}

const STEP_COLS: &str = "idempotency_key, tenant_id, enrollment_id, flow_id, node_id, node_type, outcome, port, wait_until, detail, started_at, finished_at";

fn step_row(r: &PgRow) -> StoreResult<StepRecord> {
    Ok(StepRecord {
        idempotency_key: r.try_get("idempotency_key").map_err(be)?,
        tenant_id: r.try_get("tenant_id").map_err(be)?,
        enrollment_id: r.try_get("enrollment_id").map_err(be)?,
        flow_id: r.try_get("flow_id").map_err(be)?,
        node_id: r.try_get("node_id").map_err(be)?,
        node_type: r.try_get("node_type").map_err(be)?,
        outcome: StepOutcome::parse(&r.try_get::<String, _>("outcome").map_err(be)?),
        port: r.try_get("port").map_err(be)?,
        wait_until: r.try_get("wait_until").map_err(be)?,
        detail: r.try_get("detail").map_err(be)?,
        started_at: r.try_get("started_at").map_err(be)?,
        finished_at: r.try_get("finished_at").map_err(be)?,
    })
}

fn to_json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

#[async_trait]
impl FlowStore for PgStore {
    async fn insert_flow(&self, f: &Flow) -> StoreResult<()> {
        sqlx::query(&format!("INSERT INTO canvas_flows ({FLOW_COLS}) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)"))
            .bind(f.id)
            .bind(&f.tenant_id)
            .bind(&f.name)
            .bind(&f.automation_type)
            .bind(&f.description)
            .bind(f.status.as_str())
            .bind(f.enabled)
            .bind(to_json(&f.draft))
            .bind(to_json(&f.settings))
            .bind(f.revision)
            .bind(f.published_version)
            .bind(&f.legacy_rule_id)
            .bind(&f.template_key)
            .bind(&f.created_by)
            .bind(f.created_at)
            .bind(f.updated_at)
            .execute(&self.pool)
            .await
            .map_err(|e| match &e {
                sqlx::Error::Database(d) if d.is_unique_violation() => StoreError::Conflict("already exists".into()),
                _ => be(e),
            })?;
        Ok(())
    }

    async fn get_flow(&self, tenant: &str, id: Uuid) -> StoreResult<Flow> {
        let r = sqlx::query(&format!("SELECT {FLOW_COLS} FROM canvas_flows WHERE tenant_id = $1 AND id = $2"))
            .bind(tenant)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .map_err(be)?;
        flow_row(&r)
    }

    async fn list_flows(&self, tenant: &str) -> StoreResult<Vec<Flow>> {
        let rows = sqlx::query(&format!("SELECT {FLOW_COLS} FROM canvas_flows WHERE tenant_id = $1 AND status <> 'archived' ORDER BY updated_at DESC LIMIT 1000"))
            .bind(tenant)
            .fetch_all(&self.pool)
            .await
            .map_err(be)?;
        rows.iter().map(flow_row).collect()
    }

    async fn save_flow(&self, f: &Flow, expected_revision: i64) -> StoreResult<Flow> {
        let r = sqlx::query(&format!(
            "UPDATE canvas_flows SET name=$3, automation_type=$4, description=$5, status=$6, enabled=$7, draft=$8, settings=$9,
                published_version=$10, legacy_rule_id=$11, template_key=$12, revision = revision + 1, updated_at = now()
             WHERE tenant_id=$1 AND id=$2 AND revision=$13 RETURNING {FLOW_COLS}"
        ))
        .bind(&f.tenant_id)
        .bind(f.id)
        .bind(&f.name)
        .bind(&f.automation_type)
        .bind(&f.description)
        .bind(f.status.as_str())
        .bind(f.enabled)
        .bind(to_json(&f.draft))
        .bind(to_json(&f.settings))
        .bind(f.published_version)
        .bind(&f.legacy_rule_id)
        .bind(&f.template_key)
        .bind(expected_revision)
        .fetch_optional(&self.pool)
        .await
        .map_err(be)?;
        match r {
            Some(row) => flow_row(&row),
            None => {
                // Tell "missing" apart from "changed elsewhere".
                self.get_flow(&f.tenant_id, f.id).await?;
                Err(StoreError::Conflict("this automation was changed somewhere else".into()))
            }
        }
    }

    async fn insert_version(&self, v: &FlowVersion) -> StoreResult<()> {
        let mut tx = self.pool.begin().await.map_err(be)?;
        sqlx::query("INSERT INTO canvas_flow_versions (flow_id, version, tenant_id, graph, settings, published_by, published_at) VALUES ($1,$2,$3,$4,$5,$6,$7)")
            .bind(v.flow_id)
            .bind(v.version)
            .bind(&v.tenant_id)
            .bind(to_json(&v.graph))
            .bind(to_json(&v.settings))
            .bind(&v.published_by)
            .bind(v.published_at)
            .execute(&mut *tx)
            .await
            .map_err(|e| match &e {
                sqlx::Error::Database(d) if d.is_unique_violation() => StoreError::Conflict("version exists".into()),
                _ => be(e),
            })?;
        sqlx::query("UPDATE canvas_flows SET trigger_types = $3 WHERE tenant_id = $1 AND id = $2")
            .bind(&v.tenant_id)
            .bind(v.flow_id)
            .bind(v.graph.trigger_types())
            .execute(&mut *tx)
            .await
            .map_err(be)?;
        tx.commit().await.map_err(be)?;
        Ok(())
    }

    async fn get_version(&self, tenant: &str, flow_id: Uuid, version: i32) -> StoreResult<FlowVersion> {
        let r = sqlx::query("SELECT * FROM canvas_flow_versions WHERE tenant_id=$1 AND flow_id=$2 AND version=$3")
            .bind(tenant)
            .bind(flow_id)
            .bind(version)
            .fetch_one(&self.pool)
            .await
            .map_err(be)?;
        version_row(&r)
    }

    async fn list_versions(&self, tenant: &str, flow_id: Uuid) -> StoreResult<Vec<FlowVersion>> {
        let rows = sqlx::query("SELECT * FROM canvas_flow_versions WHERE tenant_id=$1 AND flow_id=$2 ORDER BY version DESC LIMIT 200")
            .bind(tenant)
            .bind(flow_id)
            .fetch_all(&self.pool)
            .await
            .map_err(be)?;
        rows.iter().map(version_row).collect()
    }

    async fn live_flows_for_trigger(&self, tenant: &str, trigger_type: &str) -> StoreResult<Vec<Flow>> {
        let rows = sqlx::query(&format!(
            "SELECT {FLOW_COLS} FROM canvas_flows WHERE tenant_id=$1 AND enabled AND status='published' AND published_version IS NOT NULL AND $2 = ANY(trigger_types)"
        ))
        .bind(tenant)
        .bind(trigger_type)
        .fetch_all(&self.pool)
        .await
        .map_err(be)?;
        rows.iter().map(flow_row).collect()
    }

    async fn live_flows_for_trigger_all(&self, trigger_type: &str) -> StoreResult<Vec<Flow>> {
        let rows = sqlx::query(&format!(
            "SELECT {FLOW_COLS} FROM canvas_flows WHERE enabled AND status='published' AND published_version IS NOT NULL AND $1 = ANY(trigger_types)"
        ))
        .bind(trigger_type)
        .fetch_all(&self.pool)
        .await
        .map_err(be)?;
        rows.iter().map(flow_row).collect()
    }

    async fn insert_enrollment(&self, e: &Enrollment) -> StoreResult<bool> {
        let res = sqlx::query(&format!("INSERT INTO canvas_enrollments ({ENR_COLS}) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16) ON CONFLICT DO NOTHING"))
            .bind(e.id)
            .bind(&e.tenant_id)
            .bind(e.flow_id)
            .bind(e.version)
            .bind(&e.contact_id)
            .bind(e.status.as_str())
            .bind(&e.cursor)
            .bind(e.cursor_visit as i32)
            .bind(to_json(&e.visits))
            .bind(&e.context)
            .bind(e.wake_at)
            .bind(e.attempts as i32)
            .bind(&e.last_error)
            .bind(e.started_at)
            .bind(e.updated_at)
            .bind(e.finished_at)
            .execute(&self.pool)
            .await
            .map_err(be)?;
        Ok(res.rows_affected() == 1)
    }

    async fn get_enrollment(&self, id: Uuid) -> StoreResult<Enrollment> {
        let r = sqlx::query(&format!("SELECT {ENR_COLS} FROM canvas_enrollments WHERE id=$1")).bind(id).fetch_one(&self.pool).await.map_err(be)?;
        enr_row(&r)
    }

    async fn update_enrollment(&self, e: &Enrollment) -> StoreResult<()> {
        let res = sqlx::query(
            "UPDATE canvas_enrollments SET status=$2, cursor_node=$3, cursor_visit=$4, visits=$5, context=$6, wake_at=$7, attempts=$8,
                last_error=$9, updated_at=$10, finished_at=$11 WHERE id=$1",
        )
        .bind(e.id)
        .bind(e.status.as_str())
        .bind(&e.cursor)
        .bind(e.cursor_visit as i32)
        .bind(to_json(&e.visits))
        .bind(&e.context)
        .bind(e.wake_at)
        .bind(e.attempts as i32)
        .bind(&e.last_error)
        .bind(e.updated_at)
        .bind(e.finished_at)
        .execute(&self.pool)
        .await
        .map_err(be)?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    async fn last_enrollment(&self, tenant: &str, flow_id: Uuid, contact_id: &str) -> StoreResult<Option<Enrollment>> {
        let r = sqlx::query(&format!("SELECT {ENR_COLS} FROM canvas_enrollments WHERE tenant_id=$1 AND flow_id=$2 AND contact_id=$3 ORDER BY started_at DESC LIMIT 1"))
            .bind(tenant)
            .bind(flow_id)
            .bind(contact_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(be)?;
        r.as_ref().map(enr_row).transpose()
    }

    async fn list_enrollments(&self, tenant: &str, flow_id: Uuid, limit: i64) -> StoreResult<Vec<Enrollment>> {
        let rows = sqlx::query(&format!("SELECT {ENR_COLS} FROM canvas_enrollments WHERE tenant_id=$1 AND flow_id=$2 ORDER BY started_at DESC LIMIT $3"))
            .bind(tenant)
            .bind(flow_id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(be)?;
        rows.iter().map(enr_row).collect()
    }

    async fn exit_open_enrollments(&self, tenant: &str, flow_id: Uuid, now: DateTime<Utc>) -> StoreResult<u64> {
        let r = sqlx::query(
            "UPDATE canvas_enrollments SET status='exited', last_error='automation deleted', finished_at=$3, updated_at=$3, wake_at=NULL
             WHERE tenant_id=$1 AND flow_id=$2 AND status IN ('active','waiting')",
        )
        .bind(tenant)
        .bind(flow_id)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(be)?;
        Ok(r.rows_affected())
    }

    async fn lease_enrollment(&self, id: Uuid, now: DateTime<Utc>, until: DateTime<Utc>) -> StoreResult<bool> {
        let r = sqlx::query("UPDATE canvas_enrollments SET lease_until=$3 WHERE id=$1 AND (lease_until IS NULL OR lease_until <= $2)")
            .bind(id)
            .bind(now)
            .bind(until)
            .execute(&self.pool)
            .await
            .map_err(be)?;
        Ok(r.rows_affected() == 1)
    }

    async fn release_enrollment(&self, id: Uuid) -> StoreResult<()> {
        sqlx::query("UPDATE canvas_enrollments SET lease_until=NULL WHERE id=$1").bind(id).execute(&self.pool).await.map_err(be)?;
        Ok(())
    }

    async fn due_enrollments(&self, now: DateTime<Utc>, limit: i64) -> StoreResult<Vec<Uuid>> {
        let stale = now - Duration::minutes(STALE_ACTIVE_MINUTES);
        let rows = sqlx::query(
            "SELECT e.id FROM canvas_enrollments e JOIN canvas_flows f ON f.id = e.flow_id
             WHERE f.enabled AND f.status = 'published'
               AND ((e.status = 'waiting' AND (e.wake_at IS NULL OR e.wake_at <= $1)) OR (e.status = 'active' AND e.updated_at < $2))
               AND (e.lease_until IS NULL OR e.lease_until <= $1)
             ORDER BY e.wake_at NULLS FIRST LIMIT $3",
        )
        .bind(now)
        .bind(stale)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(be)?;
        rows.iter().map(|r| r.try_get::<Uuid, _>("id").map_err(be)).collect()
    }

    async fn begin_step(&self, rec: &StepRecord) -> StoreResult<StepClaim> {
        let inserted = sqlx::query(&format!(
            "INSERT INTO canvas_steps ({STEP_COLS}) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) ON CONFLICT (idempotency_key) DO NOTHING"
        ))
        .bind(&rec.idempotency_key)
        .bind(&rec.tenant_id)
        .bind(rec.enrollment_id)
        .bind(rec.flow_id)
        .bind(&rec.node_id)
        .bind(&rec.node_type)
        .bind(rec.outcome.as_str())
        .bind(&rec.port)
        .bind(rec.wait_until)
        .bind(&rec.detail)
        .bind(rec.started_at)
        .bind(rec.finished_at)
        .execute(&self.pool)
        .await
        .map_err(be)?;
        if inserted.rows_affected() == 1 {
            return Ok(StepClaim::Fresh);
        }
        let r = sqlx::query(&format!("SELECT {STEP_COLS} FROM canvas_steps WHERE idempotency_key=$1")).bind(&rec.idempotency_key).fetch_one(&self.pool).await.map_err(be)?;
        let prev = step_row(&r)?;
        Ok(match prev.outcome {
            StepOutcome::Ok | StepOutcome::Skipped => StepClaim::Done(prev),
            _ => {
                sqlx::query("UPDATE canvas_steps SET outcome='running', started_at=$2 WHERE idempotency_key=$1")
                    .bind(&rec.idempotency_key)
                    .bind(rec.started_at)
                    .execute(&self.pool)
                    .await
                    .map_err(be)?;
                StepClaim::Retry
            }
        })
    }

    async fn finish_step(&self, rec: &StepRecord) -> StoreResult<()> {
        sqlx::query("UPDATE canvas_steps SET outcome=$2, port=$3, wait_until=$4, detail=$5, finished_at=$6 WHERE idempotency_key=$1")
            .bind(&rec.idempotency_key)
            .bind(rec.outcome.as_str())
            .bind(&rec.port)
            .bind(rec.wait_until)
            .bind(&rec.detail)
            .bind(rec.finished_at)
            .execute(&self.pool)
            .await
            .map_err(be)?;
        Ok(())
    }

    async fn steps_for_enrollment(&self, tenant: &str, enrollment_id: Uuid) -> StoreResult<Vec<StepRecord>> {
        let rows = sqlx::query(&format!("SELECT {STEP_COLS} FROM canvas_steps WHERE tenant_id=$1 AND enrollment_id=$2 ORDER BY id LIMIT 2000"))
            .bind(tenant)
            .bind(enrollment_id)
            .fetch_all(&self.pool)
            .await
            .map_err(be)?;
        rows.iter().map(step_row).collect()
    }

    async fn mark_date_run(&self, tenant: &str, flow_id: Uuid, node_id: &str, date: NaiveDate) -> StoreResult<bool> {
        let r = sqlx::query("INSERT INTO canvas_date_runs (tenant_id, flow_id, node_id, run_date) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(tenant)
            .bind(flow_id)
            .bind(node_id)
            .bind(date)
            .execute(&self.pool)
            .await
            .map_err(be)?;
        Ok(r.rows_affected() == 1)
    }

    async fn brand_profile(&self, tenant: &str) -> StoreResult<BrandProfile> {
        let r = sqlx::query("SELECT profile FROM canvas_brand_profiles WHERE tenant_id=$1").bind(tenant).fetch_optional(&self.pool).await.map_err(be)?;
        Ok(match r {
            Some(row) => j(row.try_get("profile").map_err(be)?),
            None => BrandProfile::default(),
        })
    }

    async fn save_brand_profile(&self, tenant: &str, p: &BrandProfile) -> StoreResult<()> {
        sqlx::query("INSERT INTO canvas_brand_profiles (tenant_id, profile, updated_at) VALUES ($1,$2,now()) ON CONFLICT (tenant_id) DO UPDATE SET profile=EXCLUDED.profile, updated_at=now()")
            .bind(tenant)
            .bind(to_json(p))
            .execute(&self.pool)
            .await
            .map_err(be)?;
        Ok(())
    }
}
