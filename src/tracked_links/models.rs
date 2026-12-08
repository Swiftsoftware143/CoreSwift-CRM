use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// One tracked link row, as the editor reads it.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TrackedLink {
    pub id: Uuid,
    pub tenant_id: Uuid,
    /// The first tag, kept for older readers. The full set lives in `tracked_link_tags`.
    pub tag_id: Option<Uuid>,
    pub slug: String,
    pub target_url: String,
    /// What the operator calls this link ("MissedCall Responder demo").
    pub label: Option<String>,
    /// Which suggestion it came from: interest | visited | offer | custom.
    pub link_kind: Option<String>,
    /// sha256 of the destination; the unique key send-time rendering reuses.
    pub target_hash: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackedLinkWithClicks {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub tag_id: Option<Uuid>,
    pub slug: String,
    pub target_url: String,
    pub created_at: DateTime<Utc>,
    pub click_count: i64,
    pub tag_name: Option<String>,
    pub tag_color: Option<String>,
}

/// Create (or re-save) a link. `tag_id` is accepted for the old console; `tag_ids` is the editor's
/// one-or-many set. An empty set means "count the click, tag nobody".
#[derive(Debug, Deserialize)]
pub struct CreateTrackedLinkRequest {
    #[serde(default)]
    pub tag_id: Option<Uuid>,
    #[serde(default)]
    pub tag_ids: Option<Vec<Uuid>>,
    pub target_url: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub link_kind: Option<String>,
}

/// The per-link editor. Every field is optional: absent = leave it alone; `tag_ids: []` clears the set.
#[derive(Debug, Deserialize)]
pub struct UpdateTrackedLinkRequest {
    #[serde(default)]
    pub target_url: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub link_kind: Option<String>,
    #[serde(default)]
    pub tag_ids: Option<Vec<Uuid>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTrackedLinkResponse {
    pub id: Uuid,
    pub tag_id: Option<Uuid>,
    pub tag_ids: Vec<Uuid>,
    pub label: Option<String>,
    pub link_kind: String,
    pub slug: String,
    pub target_url: String,
    pub tracking_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct LinkClick {
    pub id: Uuid,
    pub tracked_link_id: Uuid,
    pub contact_id: Uuid,
    pub tenant_id: Uuid,
    pub clicked_at: DateTime<Utc>,
    pub outbound_message_id: Option<Uuid>,
    pub user_agent_hash: Option<String>,
    pub destination: Option<String>,
}
