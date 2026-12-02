//! The hot-lead bar, stored per workspace on `tenants.settings -> 'lead_tasks'`.
//!
//! The scoring engine's own bands are fixed (`src/scoring/models.rs`: <=39 interested, <=69
//! qualified, <=89 hot, else sold), and the DEFAULT bar here is the hot floor (70) so a workspace
//! that never opens the setting still gets the behaviour the card asks for. The bar is settable
//! because a workspace that sells at a lower volume may only want a task at 80 or 90.
//!
//! A missing key means the default — never "feature off". That is deliberate: the alternative
//! (absent = off) makes every EXISTING workspace silently unaffected by a shipped feature, which is
//! how a feature ships and nothing happens.

use super::models::HotLeadSettings;
use crate::errors::AppError;
use sqlx::PgPool;
use uuid::Uuid;

/// The engine's hot floor: `QUALIFIED_MAX + 1` in `src/scoring/models.rs`.
pub const DEFAULT_THRESHOLD: i32 = 70;
pub const DEFAULT_DUE_IN_DAYS: i32 = 1;
pub const THRESHOLD_MIN: i32 = 1;
pub const THRESHOLD_MAX: i32 = 100;
pub const DUE_IN_DAYS_MAX: i32 = 30;

impl Default for HotLeadSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: DEFAULT_THRESHOLD,
            due_in_days: DEFAULT_DUE_IN_DAYS,
        }
    }
}

/// Read the workspace's settings. A workspace row that has gone missing answers the defaults — the
/// caller's own credential already proved the workspace exists, and a scoring event must not fail
/// because a side effect could not read a preference.
pub async fn read(db: &PgPool, tenant_id: Uuid) -> Result<HotLeadSettings, AppError> {
    let raw: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT settings FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(db)
            .await?
            .flatten();

    let stored = raw.as_ref().and_then(|s| s.get("lead_tasks"));
    let mut out = HotLeadSettings::default();
    if let Some(v) = stored {
        if let Some(enabled) = v.get("enabled").and_then(|b| b.as_bool()) {
            out.enabled = enabled;
        }
        if let Some(threshold) = v.get("threshold").and_then(|n| n.as_i64()) {
            out.threshold = (threshold as i32).clamp(THRESHOLD_MIN, THRESHOLD_MAX);
        }
        if let Some(days) = v.get("due_in_days").and_then(|n| n.as_i64()) {
            out.due_in_days = (days as i32).clamp(0, DUE_IN_DAYS_MAX);
        }
    }
    Ok(out)
}

/// Validate a caller's change and merge it onto what is stored. Refusals name the field, so a
/// console can print the reason instead of a generic 400.
pub fn merge(
    current: &HotLeadSettings,
    change: &super::models::UpdateHotLeadSettings,
) -> Result<HotLeadSettings, AppError> {
    let mut next = current.clone();
    if let Some(enabled) = change.enabled {
        next.enabled = enabled;
    }
    if let Some(threshold) = change.threshold {
        if !(THRESHOLD_MIN as i64..=THRESHOLD_MAX as i64).contains(&threshold) {
            return Err(AppError::Validation(format!(
                "threshold must be between {THRESHOLD_MIN} and {THRESHOLD_MAX}"
            )));
        }
        next.threshold = threshold as i32;
    }
    if let Some(days) = change.due_in_days {
        if !(0..=DUE_IN_DAYS_MAX as i64).contains(&days) {
            return Err(AppError::Validation(format!(
                "due_in_days must be between 0 and {DUE_IN_DAYS_MAX}"
            )));
        }
        next.due_in_days = days as i32;
    }
    Ok(next)
}

/// Persist the settings object. `jsonb_set` with `create_missing = true` keeps every other key the
/// workspace already stores under `settings` untouched (email branding, and whatever ships next).
pub async fn write(
    db: &PgPool,
    tenant_id: Uuid,
    settings: &HotLeadSettings,
) -> Result<HotLeadSettings, AppError> {
    let value = serde_json::json!({
        "enabled": settings.enabled,
        "threshold": settings.threshold,
        "due_in_days": settings.due_in_days,
    });
    let updated: Option<Uuid> = sqlx::query_scalar(
        "UPDATE tenants \
            SET settings = jsonb_set(COALESCE(settings, '{}'::jsonb), '{lead_tasks}', $2::jsonb, true), \
                updated_at = NOW() \
          WHERE id = $1 \
          RETURNING id",
    )
    .bind(tenant_id)
    .bind(value)
    .fetch_optional(db)
    .await?;
    if updated.is_none() {
        return Err(AppError::NotFound(format!(
            "Workspace {tenant_id} not found"
        )));
    }
    Ok(settings.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::models::UpdateHotLeadSettings;

    fn change(
        enabled: Option<bool>,
        threshold: Option<i64>,
        days: Option<i64>,
    ) -> UpdateHotLeadSettings {
        UpdateHotLeadSettings {
            enabled,
            threshold,
            due_in_days: days,
        }
    }

    #[test]
    fn defaults_are_on_at_the_hot_floor() {
        let d = HotLeadSettings::default();
        assert!(d.enabled);
        assert_eq!(d.threshold, DEFAULT_THRESHOLD);
        assert_eq!(d.threshold, 70);
    }

    #[test]
    fn a_threshold_outside_the_bar_is_refused_and_named() {
        let d = HotLeadSettings::default();
        let err = merge(&d, &change(None, Some(0), None))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("threshold"),
            "refusal must name the field: {err}"
        );
        let err = merge(&d, &change(None, Some(101), None))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("threshold"),
            "refusal must name the field: {err}"
        );
        let err = merge(&d, &change(None, None, Some(31)))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("due_in_days"),
            "refusal must name the field: {err}"
        );
    }

    #[test]
    fn an_absent_field_keeps_what_was_there() {
        let stored = HotLeadSettings {
            enabled: false,
            threshold: 85,
            due_in_days: 4,
        };
        let next = merge(&stored, &change(Some(true), None, None)).unwrap();
        assert!(next.enabled);
        assert_eq!(next.threshold, 85, "an untouched field must not be reset");
        assert_eq!(next.due_in_days, 4);
    }
}
