use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The real column on `automation_rules` is **`is_active`** (nullable, default `true`) — there is
/// no `is_enabled` column; see `src/events/dispatcher.rs`, which already filtered on `is_active`.
/// `is_active` is nullable, so it is projected as `COALESCE(is_active, true)`: NULL means enabled
/// (that is what the column default encodes), and the API therefore always hands back a real
/// boolean instead of failing to decode a NULL. The engine's filters use `is_active IS NOT FALSE`
/// for the same reason.
/// The column list as a LITERAL macro, so every statement that projects it is assembled by the
/// COMPILER via `concat!` rather than by `format!` inside a request (gate rule 5d / class 14: a
/// query must not be BUILT at run time). The bytes are identical to the `const` this replaced.
macro_rules! rule_columns {
    () => {
        "id, tenant_id, name, description, trigger_type, trigger_config, \
         action_type, action_config, COALESCE(is_active, true) AS is_active, \
         automation_type, automation_group, COALESCE(counts_toward_cap, true) AS counts_toward_cap, \
         sending_hours, preset_snapshot, stop_rules, COALESCE(priority, 'normal') AS priority, \
         paused_reason, created_at, updated_at"
    };
}
pub(crate) use rule_columns;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AutomationRule {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub trigger_type: String,
    pub trigger_config: serde_json::Value,
    pub action_type: String,
    pub action_config: serde_json::Value,
    pub is_active: bool,
    /// One of the 12 master preset keys, or `own:<uuid>` for an account's own saved preset.
    pub automation_type: Option<String>,
    /// Hidden group that enforces the stop rules: sales | service | ongoing.
    pub automation_group: Option<String>,
    pub counts_toward_cap: bool,
    pub sending_hours: Option<serde_json::Value>,
    pub preset_snapshot: Option<serde_json::Value>,
    pub stop_rules: Option<serde_json::Value>,
    /// High, Normal or Low (kanban t_3381e438) — the order waiting messages leave the cap in.
    pub priority: String,
    /// Set when the rule was PARKED by the engine (kanban t_1064fdee): why it stopped, in words.
    pub paused_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateRuleRequest {
    pub name: String,
    pub description: Option<String>,
    /// REQUIRED (kanban t_1f2acf89): an automation cannot be saved without a type.
    pub automation_type: Option<String>,
    pub trigger_type: Option<String>,
    pub trigger_config: Option<serde_json::Value>,
    pub action_type: Option<String>,
    pub action_config: Option<serde_json::Value>,
    /// Steps the caller edited (same shape as the preset's `steps`). Absent = the preset's own.
    pub steps: Option<serde_json::Value>,
    pub sending_hours: Option<serde_json::Value>,
    pub counts_toward_cap: Option<bool>,
    pub stop_rules: Option<serde_json::Value>,
    /// High, Normal or Low (kanban t_3381e438). Absent = Normal.
    pub priority: Option<String>,
    /// Drafts (kanban t_990c386e). `None` (the field omitted) keeps the historical behaviour — the
    /// column defaults to `true`, so an old caller still creates an ACTIVE rule. `Some(false)` is
    /// the console's "Save as draft": the rule exists, lists, edits and deletes, and the engine's
    /// `is_active IS NOT FALSE` filters keep it from firing.
    pub is_active: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRuleRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub trigger_type: Option<String>,
    pub trigger_config: Option<serde_json::Value>,
    pub action_type: Option<String>,
    pub action_config: Option<serde_json::Value>,
    /// `is_active` is the column's real name; the legacy `is_enabled` spelling is still accepted
    /// so an existing caller does not break. `None` = "leave as is" (see the COALESCE in the UPDATE).
    #[serde(alias = "is_enabled")]
    pub is_active: Option<bool>,
    pub automation_type: Option<String>,
    pub counts_toward_cap: Option<bool>,
    pub sending_hours: Option<serde_json::Value>,
    pub stop_rules: Option<serde_json::Value>,
    /// High, Normal or Low (kanban t_3381e438). Absent = leave as is.
    pub priority: Option<String>,
    /// Turning a renewal reminder off needs this confirmation (some locations require it).
    pub confirm_renewal_off: Option<bool>,
}
