use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ScoreRule {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub event_type: String,
    pub points: i32,
    pub direction: String,
    pub is_active: bool,
    pub is_default: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Score {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub contact_id: Uuid,
    pub total_score: i32,
    pub category: String,
    pub fit_score: i32,
    pub engagement_score: i32,
    pub ready_until: Option<DateTime<Utc>>,
    pub last_event_type: Option<String>,
    pub last_event_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ScoreHistory {
    pub id: Uuid,
    pub contact_id: Uuid,
    pub rule_id: Option<Uuid>,
    pub points: i32,
    pub previous_score: i32,
    pub new_score: i32,
    pub reason: Option<String>,
    pub event_type: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct ScoreEventRequest {
    pub event_type: String,
    pub description: Option<String>,
}

pub const INTERESTED_MAX: i32 = 39;
pub const QUALIFIED_MAX: i32 = 69;
pub const HOT_MAX: i32 = 89;

// ── THE SPEC'S NUMBERS (one place) ─────────────────────────────────────────────────────────────
// Every contact scores 0-100 = FIT (max 30) + ENGAGEMENT (max 70).
pub const FIT_MAX: i32 = 30;
pub const ENGAGEMENT_MAX: i32 = 70;
// Bands: Hot >= 70, Warm 40-69, Cool 15-39, Cold < 15.
pub const HOT_MIN: i32 = 70;
pub const WARM_MIN: i32 = 40;
pub const COOL_MIN: i32 = 15;
// Points fade: count fully 14 days, half until day 30, zero after.
pub const DECAY_FULL_SECS: i64 = 14 * 86_400;
pub const DECAY_HALF_SECS: i64 = 30 * 86_400;
// Ready now: a booking, a quote request or a call shows HOT for 72 hours whatever the score.
pub const READY_HOURS: i64 = 72;
// Clicks are capped at 25 points per rolling 30 days.
pub const CLICK_CAP_POINTS: i32 = 25;
pub const CLICK_CAP_SECS: i64 = 30 * 86_400;

/// The band a score lands in: Hot >= 70, Warm 40-69, Cool 15-39, Cold < 15.
pub fn band_for(score: i32) -> &'static str {
    if score >= HOT_MIN {
        "hot"
    } else if score >= WARM_MIN {
        "warm"
    } else if score >= COOL_MIN {
        "cool"
    } else {
        "cold"
    }
}

/// What one history row is worth today, at `age_secs` old: full for 14 days, half until day 30, zero after.
pub fn decayed_points(points: i32, age_secs: i64) -> i32 {
    if age_secs <= DECAY_FULL_SECS {
        points
    } else if age_secs <= DECAY_HALF_SECS {
        points / 2
    } else {
        0
    }
}

/// Total = FIT (capped at 30) + ENGAGEMENT (capped at 70), never outside 0..100.
pub fn total_from_parts(fit: i32, engagement: i32) -> i32 {
    (fit.clamp(0, FIT_MAX) + engagement.clamp(0, ENGAGEMENT_MAX)).clamp(0, 100)
}

/// Click events share ONE 30-day cap of 25 points.
pub fn is_click_event(event_type: &str) -> bool {
    matches!(
        event_type,
        "link_clicked" | "pricing_click" | "survey_click"
    )
}

/// The events that make a contact "ready now" (HOT for 72 hours whatever the score).
pub fn makes_ready_now(event_type: &str) -> bool {
    matches!(
        event_type,
        "booking_completed" | "quote_requested" | "call_logged"
    )
}

/// Email opens score ZERO (the spec). The call sites no longer fire it; the engine refuses it too.
pub fn scores_zero(event_type: &str) -> bool {
    matches!(event_type, "email_opened")
}

/// The scoring event a tracked-link click means, read from the link's own category (slug or
/// the workspace's editable label): survey/quiz → survey_click, pricing/upgrade → pricing_click,
/// anything else → link_clicked.
pub fn click_event_for_category(category: &str) -> &'static str {
    let c = category.trim().to_ascii_lowercase();
    if c.contains("survey") || c.contains("quiz") || c.contains("poll") {
        "survey_click"
    } else if c.contains("pricing") || c.contains("price") || c.contains("upgrade") {
        "pricing_click"
    } else {
        "link_clicked"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_follow_the_spec_boundaries() {
        assert_eq!(band_for(0), "cold");
        assert_eq!(band_for(14), "cold");
        assert_eq!(band_for(15), "cool");
        assert_eq!(band_for(39), "cool");
        assert_eq!(band_for(40), "warm");
        assert_eq!(band_for(69), "warm");
        assert_eq!(band_for(70), "hot");
        assert_eq!(band_for(100), "hot");
    }

    #[test]
    fn points_fade_14_then_half_until_30_then_zero() {
        assert_eq!(decayed_points(20, 0), 20);
        assert_eq!(decayed_points(20, 14 * 86_400), 20);
        assert_eq!(decayed_points(20, 14 * 86_400 + 1), 10);
        assert_eq!(decayed_points(20, 30 * 86_400), 10);
        assert_eq!(decayed_points(20, 30 * 86_400 + 1), 0);
        assert_eq!(decayed_points(-15, 20 * 86_400), -7);
    }

    #[test]
    fn fit_and_engagement_are_capped() {
        assert_eq!(total_from_parts(50, 0), 30);
        assert_eq!(total_from_parts(30, 90), 100);
        assert_eq!(total_from_parts(10, 20), 30);
        assert_eq!(total_from_parts(-5, -5), 0);
    }

    #[test]
    fn click_events_and_ready_events_are_named() {
        assert!(is_click_event("link_clicked"));
        assert!(is_click_event("survey_click"));
        assert!(is_click_event("pricing_click"));
        assert!(!is_click_event("form_submit"));
        assert!(makes_ready_now("booking_completed"));
        assert!(makes_ready_now("quote_requested"));
        assert!(makes_ready_now("call_logged"));
        assert!(scores_zero("email_opened"));
        assert_eq!(click_event_for_category("Survey"), "survey_click");
        assert_eq!(
            click_event_for_category("Pricing or upgrade"),
            "pricing_click"
        );
        assert_eq!(click_event_for_category("offer"), "link_clicked");
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ScoringWebhook {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub url: String,
    pub min_score: i32,
    pub max_score: Option<i32>,
    pub event_type: Option<String>,
    pub headers: serde_json::Value,
    pub is_active: bool,
    pub last_fired_at: Option<DateTime<Utc>>,
    pub failure_count: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateWebhookRequest {
    pub name: String,
    pub url: String,
    pub min_score: i32,
    pub max_score: Option<i32>,
    pub event_type: Option<String>,
    pub headers: Option<serde_json::Value>,
}

pub fn score_category(score: i32) -> &'static str {
    band_for(score)
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ScoringThreshold {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub pipeline_id: Uuid,
    pub min_score: i32,
    pub max_score: Option<i32>,
    pub target_stage_id: Uuid,
    pub action: String,
    pub action_config: serde_json::Value,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateThresholdRequest {
    pub pipeline_id: Uuid,
    pub min_score: i32,
    pub max_score: Option<i32>,
    pub target_stage_id: Uuid,
    pub action: Option<String>,
    pub action_config: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct CreateRuleRequest {
    pub name: String,
    pub event_type: String,
    pub points: i32,
    pub direction: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRuleRequest {
    pub name: Option<String>,
    pub event_type: Option<String>,
    pub points: Option<i32>,
    pub direction: Option<String>,
    pub is_active: Option<bool>,
}
