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
    /// What the operator calls this link ("MissedCall Respondr demo").
    pub label: Option<String>,
    /// Legacy suggestion kind: interest | visited | offer | custom (or a catalogue slug).
    pub link_kind: Option<String>,
    /// sha256 of the destination; the unique key send-time rendering reuses.
    pub target_hash: Option<String>,
    /// The link type from the catalogue (link_categories.slug), e.g. survey | offer | booking.
    pub category: String,
    /// Automation started when this link is clicked (optional).
    pub automation_rule_id: Option<Uuid>,
    /// Tag applied only on a completion signal (or after completion_after_clicks clicks).
    pub completion_tag_id: Option<Uuid>,
    pub completion_after_clicks: i32,
    /// Ignore bot/scanner clicks for tagging (migration 321).
    pub bot_filter: bool,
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
    /// Each name is a tag the click should add: found or created in the tenant, merged with
    /// `tag_ids` and deduped by tag id (migration 332, §3).
    #[serde(default)]
    pub tag_names: Option<Vec<String>>,
    /// For a `preference` link: the chosen topic becomes the `interest-<topic>` tag.
    #[serde(default)]
    pub topic: Option<String>,
    pub target_url: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub link_kind: Option<String>,
    /// Catalogue slug (survey | offer | booking | content | download | outgoing | preference | custom).
    #[serde(default)]
    pub category: Option<String>,
    /// Rule to start when this link is clicked. Empty string / "none" = none.
    #[serde(default)]
    pub automation_rule_id: Option<String>,
    /// Completion tag (optional). Empty string / "none" = none.
    #[serde(default)]
    pub completion_tag_id: Option<String>,
    #[serde(default)]
    pub completion_after_clicks: Option<i32>,
    #[serde(default)]
    pub bot_filter: Option<bool>,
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
    /// Each name is a tag the click should add: found or created in the tenant, merged with
    /// `tag_ids` and deduped by tag id (migration 332, §3).
    #[serde(default)]
    pub tag_names: Option<Vec<String>>,
    /// For a `preference` link: the chosen topic becomes the `interest-<topic>` tag.
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    /// Absent = leave; "" or "none" = clear; uuid = set.
    #[serde(default)]
    pub automation_rule_id: Option<String>,
    /// Absent = leave; "" or "none" = clear; uuid = set.
    #[serde(default)]
    pub completion_tag_id: Option<String>,
    #[serde(default)]
    pub completion_after_clicks: Option<i32>,
    #[serde(default)]
    pub bot_filter: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTrackedLinkResponse {
    pub id: Uuid,
    pub tag_id: Option<Uuid>,
    pub tag_ids: Vec<Uuid>,
    pub label: Option<String>,
    pub link_kind: String,
    pub category: String,
    pub automation_rule_id: Option<Uuid>,
    pub completion_tag_id: Option<Uuid>,
    pub completion_after_clicks: i32,
    pub bot_filter: bool,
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
    pub token_id: Option<Uuid>,
    pub is_bot: bool,
    pub filtered_reason: Option<String>,
    pub completed_at: Option<DateTime<Utc>>,
    pub completion_source: Option<String>,
}
