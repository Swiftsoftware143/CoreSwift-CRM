//! A booking calendar picked in an automation (kanban t_1064fdee, Card 19).
//!
//! "A calendar created here appears in the automation dropdown without any extra setup."
//!
//! The dropdown lists this ACCOUNT'S OWN calendars by name and saves the calendar's ID — never
//! its web address — so:
//!   * a calendar renamed (or given a new address) still sends the right link, because the URL is
//!     resolved from the ID at SEND time;
//!   * a calendar switched off or deleted PARKS the automation with a reason and sends nothing,
//!     instead of mailing a dead link to a customer.
//!
//! One vocabulary: `business.calendar_link` (the existing token), plus `calendar.name` and
//! `calendar.link` (the same address) for a message that wants to name the calendar.

use super::models::AutomationRule;
use crate::errors::AppError;
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

/// The public page a calendar link opens. The host is one knob (`BOOKING_PUBLIC_BASE`), so a
/// deployment on its own domain needs no code change.
pub fn calendar_public_url(slug: &str) -> String {
    let base = std::env::var("BOOKING_PUBLIC_BASE")
        .ok()
        .map(|b| b.trim().trim_end_matches('/').to_string())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "https://booking.coreswiftcrm.com".to_string());
    format!("{base}/book/{slug}")
}

/// One row of the dropdown.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct CalendarOption {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub slug: String,
    pub is_active: bool,
}

impl CalendarOption {
    pub fn public_url(&self) -> String {
        calendar_public_url(&self.slug)
    }
}

/// Every calendar of this account — active first, then by name. Nothing is filtered out: a
/// switched-off calendar still has to be VISIBLE, because automations can point at it and the
/// owner needs to see which ones are affected.
pub async fn options(db: &PgPool, tenant_id: Uuid) -> Result<Vec<CalendarOption>, AppError> {
    let rows: Vec<CalendarOption> = sqlx::query_as(
        "SELECT id, name, kind, slug, COALESCE(is_active, true) AS is_active \
           FROM booking_calendars \
          WHERE tenant_id = $1 \
          ORDER BY COALESCE(is_active, true) DESC, lower(name) ASC",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

/// The calendar a rule names, resolved NOW (at send time).
pub enum CalendarState {
    /// Found and switched on: safe to link.
    Usable(CalendarOption),
    /// Found but switched off: park the automation, send nothing.
    Off(CalendarOption),
    /// No such calendar on this account: park the automation, send nothing.
    Gone,
}

pub async fn resolve(
    db: &PgPool,
    tenant_id: Uuid,
    calendar_id: Uuid,
) -> Result<CalendarState, AppError> {
    let row: Option<CalendarOption> = sqlx::query_as(
        "SELECT id, name, kind, slug, COALESCE(is_active, true) AS is_active \
           FROM booking_calendars WHERE id = $1 AND tenant_id = $2",
    )
    .bind(calendar_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    Ok(match row {
        None => CalendarState::Gone,
        Some(c) if !c.is_active => CalendarState::Off(c),
        Some(c) => CalendarState::Usable(c),
    })
}

/// The calendar ID a rule's action config names, if any.
pub fn named_calendar(rule: &AutomationRule) -> Option<Uuid> {
    rule.action_config
        .get("calendar_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| Uuid::parse_str(s).ok())
}

/// PARK the automation: switch it off, record why, and give the owner a task to fix it. Nothing
/// else is sent from this rule until someone repoints it or turns it back on.
pub async fn park_rule(db: &PgPool, rule: &AutomationRule, tenant_id: Uuid, reason: &str) {
    let _ = sqlx::query(
        "UPDATE automation_rules \
            SET is_active = false, paused_reason = $2, updated_at = NOW() \
          WHERE id = $1 AND tenant_id = $3",
    )
    .bind(rule.id)
    .bind(reason)
    .bind(tenant_id)
    .execute(db)
    .await;
    // The owner is TOLD on their task list — a parked automation that nobody notices is a silent
    // outage of the thing they built.
    let new = crate::tasks::models::NewTask {
        title: format!("Automation paused: {}", rule.name),
        notes: Some(reason.to_string()),
        due_date: Some(chrono::Utc::now().date_naive()),
        priority: "high".to_string(),
        contact_id: None,
        opportunity_id: None,
        assigned_to: None,
        created_by: None,
        source: "automation".to_string(),
        source_key: Some(format!("automation-paused:{}", rule.id)),
        trigger_score: None,
        trigger_category: None,
    };
    if let Err(e) = crate::tasks::writer::insert(db, tenant_id, &new).await {
        tracing::warn!(rule = %rule.id, error = %e, "the paused-automation task could not be written");
    }
    tracing::warn!(rule = %rule.id, tenant = %tenant_id, reason, "automation parked — calendar link not sent");
}

/// Fill the calendar tokens into a render map. `business.calendar_link` is the existing template
/// vocabulary; `calendar.name` / `calendar.link` / `calendar.url` are the same facts by name.
pub fn apply_tokens(vars: &mut serde_json::Value, cal: &CalendarOption) {
    let url = cal.public_url();
    if let Some(obj) = vars.as_object_mut() {
        obj.insert("business.calendar_link".into(), serde_json::json!(url));
        obj.insert("calendar.name".into(), serde_json::json!(cal.name));
        obj.insert("calendar.link".into(), serde_json::json!(url));
        obj.insert("calendar.url".into(), serde_json::json!(url));
    }
}

/// What was chosen: the two merge fields a template can use without naming a token.
pub fn token_list() -> Vec<&'static str> {
    vec![
        "business.calendar_link",
        "calendar.name",
        "calendar.link",
        "calendar.url",
    ]
}
