use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct List {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub list_type: String,
    #[sqlx(rename = "dynamic_rules")]
    pub rules: Option<serde_json::Value>,
    pub member_count: Option<i32>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// The From identity a broadcast to this list sends as when the request names none (kanban
    /// t_198daf74). NULL = the workspace identity.
    pub from_address: Option<String>,
    pub from_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ListMember {
    pub id: Uuid,
    pub list_id: Uuid,
    pub contact_id: Uuid,
    pub tenant_id: Uuid,
    pub added_manually: bool,
    pub added_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListRule {
    pub field: String,
    pub operator: String,
    pub value: serde_json::Value,
}

#[derive(Debug, Deserialize)]
pub struct CreateListRequest {
    pub name: String,
    pub description: Option<String>,
    pub list_type: Option<String>,
    pub rules: Option<Vec<ListRule>>,
    /// This list's own From identity for broadcasts to it (kanban t_198daf74). Optional, so every
    /// existing caller keeps working and a list with neither is the workspace identity.
    pub from_address: Option<String>,
    pub from_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateListRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub list_type: Option<String>,
    pub rules: Option<Vec<ListRule>>,
    pub is_active: Option<bool>,
    /// The list's own From address. An empty string CLEARS it; absent leaves it as it was.
    pub from_address: Option<String>,
    /// The list's own From display name ("David Giraudy, Publisher, Boca Luxe Ledger"). '' clears.
    pub from_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AddMemberRequest {
    pub contact_id: Uuid,
}
