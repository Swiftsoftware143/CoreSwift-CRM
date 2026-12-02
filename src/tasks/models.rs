//! Task models — the workspace task list (`tasks`, migration 249).
//!
//! A task is the WORK half of lead scoring: when a contact crosses the workspace's hot-lead bar the
//! engine writes one row here (`source = 'score_threshold'`) so the follow-up is scheduled instead
//! of noticed by luck. A person can also write one by hand (`source = 'manual'`).

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The column list as a LITERAL macro, so every statement that projects it is assembled by the
/// COMPILER via `concat!` rather than by `format!` (gate rule 5d: a query must not be BUILT at run
/// time). Same shape the automation module uses for `automation_rules`.
macro_rules! task_columns {
    () => {
        "id, tenant_id, title, notes, due_date, status, priority, contact_id, \
         opportunity_id, assigned_to, source, trigger_score, trigger_category, \
         completed_at, created_at, updated_at"
    };
}
pub(crate) use task_columns;

/// One task row.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Task {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub title: String,
    pub notes: Option<String>,
    pub due_date: Option<NaiveDate>,
    pub status: String,
    pub priority: String,
    pub contact_id: Option<Uuid>,
    pub opportunity_id: Option<Uuid>,
    pub assigned_to: Option<Uuid>,
    pub source: String,
    pub trigger_score: Option<i32>,
    pub trigger_category: Option<String>,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A task with the lead it is about — what the console list renders, so the screen never has to
/// join two routes to show "who is this about and how hot are they".
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct TaskWithLead {
    pub id: Uuid,
    pub title: String,
    pub notes: Option<String>,
    pub due_date: Option<NaiveDate>,
    pub status: String,
    pub priority: String,
    pub contact_id: Option<Uuid>,
    pub contact_name: Option<String>,
    pub contact_email: Option<String>,
    /// The contact's score NOW (not the score that raised the task — that is `trigger_score`).
    pub contact_score: Option<i32>,
    pub contact_category: Option<String>,
    pub opportunity_id: Option<Uuid>,
    pub assigned_to: Option<Uuid>,
    pub source: String,
    pub trigger_score: Option<i32>,
    pub trigger_category: Option<String>,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Everything the insert needs. Built by the two callers (a person's create, the score engine) so
/// there is ONE statement that writes a task.
#[derive(Debug, Clone)]
pub struct NewTask {
    pub title: String,
    pub notes: Option<String>,
    pub due_date: Option<NaiveDate>,
    pub priority: String,
    pub contact_id: Option<Uuid>,
    pub opportunity_id: Option<Uuid>,
    pub assigned_to: Option<Uuid>,
    pub created_by: Option<Uuid>,
    /// `manual` | `score_threshold`.
    pub source: String,
    /// NULL for a manual task; the idempotency key for a generated one.
    pub source_key: Option<String>,
    pub trigger_score: Option<i32>,
    pub trigger_category: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTaskRequest {
    pub title: String,
    pub notes: Option<String>,
    /// `YYYY-MM-DD`. Absent plus `due_in_days` absent means "no date".
    pub due_date: Option<String>,
    /// Convenience for the console's quick-add: due N days from today.
    pub due_in_days: Option<i64>,
    pub priority: Option<String>,
    pub contact_id: Option<Uuid>,
    pub opportunity_id: Option<Uuid>,
    pub assigned_to: Option<Uuid>,
}

/// Every field optional: an update changes what it is given and leaves the rest alone.
#[derive(Debug, Deserialize)]
pub struct UpdateTaskRequest {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub due_date: Option<String>,
    pub priority: Option<String>,
    pub contact_id: Option<Uuid>,
    pub opportunity_id: Option<Uuid>,
    pub assigned_to: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
pub struct ListTasksParams {
    /// `open` (default) | `done` | `all`.
    pub status: Option<String>,
    pub contact_id: Option<Uuid>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// The lead-task generation settings a workspace can change (stored on `tenants.settings`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HotLeadSettings {
    pub enabled: bool,
    /// The score a contact has to REACH for a follow-up task to be created.
    pub threshold: i32,
    /// How many days from today the generated task is due.
    pub due_in_days: i32,
}

#[derive(Debug, Deserialize)]
pub struct UpdateHotLeadSettings {
    pub enabled: Option<bool>,
    pub threshold: Option<i64>,
    pub due_in_days: Option<i64>,
}

pub const TASK_PRIORITIES: [&str; 3] = ["low", "normal", "high"];
