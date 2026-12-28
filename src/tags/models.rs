use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TagCategory {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub color: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Tag {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub category_id: Option<Uuid>,
    pub name: String,
    pub color: Option<String>,
    pub parent_id: Option<Uuid>,
    pub is_active: bool,
    /// Minted from a product default (a link type's click/completion tag, lead temperature, ...)
    /// rather than typed by the operator (migration 332).
    pub is_system: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagWithCounts {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub category_id: Option<Uuid>,
    pub name: String,
    pub color: Option<String>,
    pub parent_id: Option<Uuid>,
    pub is_active: bool,
    pub is_system: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub contact_count: i64,
    pub workflow_count: i64,
    pub integration_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TagAssignment {
    pub id: Uuid,
    pub tag_id: Uuid,
    pub entity_type: String,
    pub entity_id: Uuid,
    pub tenant_id: Uuid,
    pub assigned_by: Option<Uuid>,
    pub assigned_at: DateTime<Utc>,
}

/// One automation rule that listens for a tag (kanban t_5d521221). Only the fields the Tags
/// screen shows: what the rule is called, what it does, whether it is live, and its own counters.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TagAttachedRule {
    pub id: Uuid,
    pub name: String,
    pub trigger_type: String,
    pub action_type: String,
    pub is_active: bool,
    pub execution_count: i32,
    pub last_executed_at: Option<DateTime<Utc>>,
}

/// One email sequence whose trigger names a tag, with the numbers an operator asks for: is the
/// campaign live, how many people are mid-sequence, and when the soonest of them is due to send.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TagAttachedSequence {
    pub id: Uuid,
    pub name: String,
    pub status: String,
    /// The campaign is live (`status = 'active'`), the same test the enrolment writer applies.
    pub is_active: bool,
    pub trigger_type: String,
    pub active_enrolments: i64,
    pub next_send_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct CreateCategoryRequest {
    pub name: String,
    pub color: Option<String>,
    /// True = one tag from this category per contact (Hot OR Warm). Assigning a second one
    /// removes the first — enforced by a database trigger, so every writer obeys it.
    #[serde(default)]
    pub is_exclusive: bool,
}
#[derive(Debug, Deserialize)]
pub struct UpdateCategoryRequest {
    pub name: Option<String>,
    pub color: Option<String>,
    pub is_exclusive: Option<bool>,
}
#[derive(Debug, Deserialize)]
pub struct CreateTagRequest {
    pub name: String,
    pub category_id: Option<Uuid>,
    pub color: Option<String>,
    pub parent_id: Option<Uuid>,
}
#[derive(Debug, Deserialize)]
pub struct UpdateTagRequest {
    pub name: Option<String>,
    pub category_id: Option<Uuid>,
    pub color: Option<String>,
    pub parent_id: Option<Uuid>,
    pub is_active: Option<bool>,
}
#[derive(Debug, Deserialize)]
pub struct AssignTagRequest {
    pub tag_id: Uuid,
    pub entity_type: String,
    pub entity_id: Uuid,
}
