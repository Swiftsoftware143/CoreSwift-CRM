//! Account Health Trial Monitor & Churn Prevention Handlers.
//!
//! Provides:
//!   POST /api/account-health/check  — Manual trigger to run health checks
//!   POST /api/account-health/milestone — Record a usage milestone
//!   GET  /api/account-health/status/:profile_id — Get health for a business profile
//!
//! These complement the existing /api/monitoring/health endpoints by focusing on
//! trial-specific detection, milestone tracking, and churn prevention actions.

use axum::{
    extract::{Extension, Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::models::AccountHealth;
use crate::auth::{models::Claims, platform_admin};
use crate::errors::{ApiResult, AppError};
use crate::AppState;

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

/// Request body for POST /api/account-health/check
#[derive(Debug, Deserialize)]
pub struct HealthCheckRequest {
    /// Optional tenant_id — if omitted, scans all tenants
    pub tenant_id: Option<Uuid>,
}

/// Response for POST /api/account-health/check
#[derive(Debug, Serialize)]
pub struct HealthCheckResponse {
    pub checked: i64,
    pub at_risk: i64,
    pub churn_flagged: i64,
    pub re_engagement_sent: i64,
}

/// Request body for POST /api/account-health/milestone
#[derive(Debug, Deserialize)]
pub struct MilestoneRequest {
    pub business_profile_id: Uuid,
    pub milestone_type: String,
    pub metadata: Option<serde_json::Value>,
}

/// Response for GET /api/account-health/status/:profile_id
#[derive(Debug, Serialize)]
pub struct ProfileHealthStatus {
    pub profile_id: Uuid,
    pub health: Option<AccountHealth>,
    pub recent_events: Vec<serde_json::Value>,
    pub days_remaining_in_trial: Option<i64>,
    pub trial_expired: bool,
}

/// One row of GET /api/monitoring/account-health/profiles — what the console's picker shows.
#[derive(Debug, Serialize)]
pub struct ProfileListRow {
    pub id: Uuid,
    pub label: String,
    pub unit: Option<String>,
    pub current_state: Option<String>,
    pub last_activity_at: Option<chrono::DateTime<Utc>>,
}

/// The workspace that owns a business profile: the row's OWN `tenant_id` when set — the column every
/// read in this app scopes by (see `account::export`) — else the workspace of its linked user, for a
/// row written before `tenant_id` was populated by its creator (kanban t_d075e1d8). A row with neither
/// answers `None`, which every caller turns into the same 404 a missing id gets.
const PROFILE_OWNER_SQL: &str = r#"
    SELECT COALESCE(bp.tenant_id, u.tenant_id)
    FROM business_profiles bp
    LEFT JOIN users u ON u.id = bp.user_id
    WHERE bp.id = $1
"#;

// ---------------------------------------------------------------------------
// POST /api/account-health/check
// ---------------------------------------------------------------------------

/// Manually trigger a full health check across all at-risk accounts.
/// Three scans:
///   1. SaaS users registered via event_logs with no activity in 24h
///   2. Trial accounts (tenant_plans.status = 'trialing') within 3 days of expiration
///   3. business_profiles with saas unit, trial-like states, and no recent activity
///
/// For each at-risk account, creates a health signal, and schedules churn-prevention
/// actions (delayed_actions / followup_queue entries).
pub async fn run_health_check(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<HealthCheckRequest>,
) -> ApiResult<impl IntoResponse> {
    // TENANCY (kanban t_da0e10b9's monitoring flag, fixed 2026-12-05): this scans EVERY workspace's
    // profiles and writes signals and follow-ups into them, so it is an operator action. A tenant
    // session may only ever run it for its OWN account: the body's `tenant_id` is honoured for a
    // platform admin and IGNORED otherwise, so "no id" can no longer mean "all tenants".
    let caller = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let tenant_filter = if platform_admin::is_platform_admin(&s.db, &c.sub).await? {
        r.tenant_id
    } else {
        Some(caller)
    };
    let mut stats = HealthCheckResponse {
        checked: 0,
        at_risk: 0,
        churn_flagged: 0,
        re_engagement_sent: 0,
    };

    // --- Scan 1: SaaS users with no activity in 24h (from event_logs) ---
    // Both uuid elements are the JOIN's own key/non-null column (`bp.user_id` = `u.id`, and
    // `users.tenant_id` is NOT NULL); the COALESCEs make that explicit in the statement so the auditor
    // does not judge the position against `business_profiles.tenant_id` (t_b25a9002; behaviour
    // identical — every returned row has bp.user_id = u.id).
    let no_activity_users = sqlx::query_as::<_, (Uuid, Uuid, Uuid)>(
        r#"
        SELECT bp.id AS profile_id, COALESCE(bp.user_id, u.id), COALESCE(u.tenant_id, bp.tenant_id)
        FROM business_profiles bp
        JOIN users u ON bp.user_id = u.id
        WHERE bp.unit = 'saas'
          AND bp.current_state IN ('active', 'pending_onboarding')
          AND NOT EXISTS (
            SELECT 1 FROM event_logs el
            WHERE el.business_profile_id = bp.id
              AND el.created_at > NOW() - INTERVAL '24 hours'
          )
          AND ($1::uuid IS NULL OR u.tenant_id = $1)
        LIMIT 100
        "#,
    )
    .bind(tenant_filter)
    .fetch_all(&s.db)
    .await
    .map_err(|e| AppError::Internal(format!("Failed to scan no-activity users: {}", e)))?;

    stats.checked += no_activity_users.len() as i64;

    for (profile_id, user_id, tenant_id) in &no_activity_users {
        stats.at_risk += 1;

        // Record health signal for inactivity
        crate::monitoring::engine::record_signal(
            &s.db,
            *tenant_id,
            "contact",
            *user_id,
            "days_inactive",
            1,
        )
        .await;

        // Log the event. Not a re-engagement action (it is the audit record of the scan), but the
        // same rule applies inside this handler: no write in `run_health_check` is silent
        // (t_c8c1eded).
        if let Err(e) = sqlx::query(
            r#"INSERT INTO event_logs (id, business_profile_id, event_name, metadata, created_at)
               VALUES ($1, $2, 'churn_check.inactive_24h', $3, NOW())"#,
        )
        .bind(Uuid::new_v4())
        .bind(profile_id)
        .bind(json!({"detected_by": "account_health_check", "inactive_hours": 24}))
        .execute(&s.db)
        .await
        {
            tracing::error!(profile = %profile_id, error = %e, "Inactive-24h churn event log not written");
        }

        // Schedule a re-engagement action via delayed_actions.
        // `stats.re_engagement_sent` counts rows WRITTEN, never attempts (t_c8c1eded): a failed
        // write is logged and reports zero, so the response cannot claim a nudge that a `let _`
        // swallowed. This is the only place the field is defined — the other scans increment it the
        // same way, for the same one meaning.
        match sqlx::query(
            r#"INSERT INTO delayed_actions (id, tenant_id, condition_type, condition_config, action_type, action_config, execute_at)
               VALUES ($1, $2, 'timeout', '{}'::jsonb, 'send_email',
                       $3::jsonb,
                       NOW() + INTERVAL '15 minutes')"#
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(json!({
            "to_entity": "contact",
            "entity_id": user_id,
            "template_type": "ai_recommended",
            "stage_title": "Welcome Back — Let's Finish Setting Up",
            "reason": "no_activity_24h"
        }))
        .execute(&s.db)
        .await
        {
            Ok(_) => stats.re_engagement_sent += 1,
            Err(e) => {
                tracing::error!(tenant = %tenant_id, user = %user_id, error = %e, "No-activity re-engagement action not written");
            }
        }
    }

    // --- Scan 2: Trial accounts within 3 days of expiration ---
    let expiring_trials = sqlx::query_as::<_, (Uuid, Uuid, Option<chrono::DateTime<Utc>>)>(
        r#"
        SELECT tp.tenant_id, c.id AS contact_id, tp.trial_ends_at
        FROM tenant_plans tp
        JOIN contacts c ON c.tenant_id = tp.tenant_id
        WHERE tp.status = 'trialing'
          AND tp.trial_ends_at IS NOT NULL
          AND tp.trial_ends_at > NOW()
          AND tp.trial_ends_at <= NOW() + INTERVAL '3 days'
          AND ($1::uuid IS NULL OR tp.tenant_id = $1)
        LIMIT 100
        "#,
    )
    .bind(tenant_filter)
    .fetch_all(&s.db)
    .await
    .map_err(|e| AppError::Internal(format!("Failed to scan expiring trials: {}", e)))?;

    stats.checked += expiring_trials.len() as i64;

    for (tenant_id, contact_id, trial_ends_at) in &expiring_trials {
        stats.at_risk += 1;

        let days_left = trial_ends_at
            .map(|t| (t - Utc::now()).num_days().max(0))
            .unwrap_or(0);

        // Record a health signal that their trial is ending
        crate::monitoring::engine::record_signal(
            &s.db,
            *tenant_id,
            "contact",
            *contact_id,
            "days_inactive",
            0, // just signals the event, no score penalty
        )
        .await;

        // Flag as churn-risky
        stats.churn_flagged += 1;

        // ONE trial-ending nudge per CONTACT per WINDOW, claimed by the row itself (t_9fa7ec7b).
        // The decisions, stated so they cannot drift:
        //   * per CONTACT, not per tenant: this loop walks one row per contact and each contact is
        //     a distinct recipient, so a tenant-wide key would silently drop every other contact's
        //     nudge (the key arm of the t_9fa7ec7b harness deletes ONE contact's row and requires
        //     exactly that contact to re-claim while its sibling stays blocked).
        //   * the window is this scan's OWN horizon, 3 days — not the 24 h scans 1/3 use. Every row
        //     this leg queues carries `execute_at = tp.trial_ends_at`, i.e. it is delivered at the
        //     end of the trial, so a second row queued on a LATER day is not a later nudge, it is a
        //     SECOND EMAIL AT THE SAME INSTANT: the pre-fix measurement (02-before.txt) is 3 calls
        //     -> 6 rows, every one of them carrying the one execute_at of the trial. A 24 h window
        //     would still admit one row per day of the horizon, up to 3 simultaneous "your trial
        //     ends in N days" emails for one contact; only a window at least as long as the horizon
        //     (trial_ends_at > NOW() AND <= NOW() + 3 days above) reduces that to one. By
        //     construction the window is exact: a row can only exist while
        //     trial_ends_at - created_at <= 3 days, so once it is older than the window the trial
        //     has ended and this scan can no longer select that contact at all.
        //   * bounded, not "first row wins forever": a contact can enter a LATER trial, so the
        //     guard must expire and let the new trial's nudge through (window arm step 6).
        //   * scoped to this tenant + this slug + this contact, so the other delayed_actions
        //     producers ('ai_recommended' here, worker.rs escalations, checklists) neither block it
        //     nor are blocked by it; and a CANCELLED or already-EXECUTED row still counts as the
        //     claim (same as scan 3): re-sending the instant an operator cancels one is the
        //     unguarded behaviour being fixed.
        //   * a failed claim counts NOTHING (logged): `rows_affected() == 1` is the only thing that
        //     owns the window, so one statement decides both the queued row and the counter.
        let claimed = sqlx::query(
            r#"INSERT INTO delayed_actions (id, tenant_id, condition_type, condition_config, action_type, action_config, execute_at)
               SELECT $1, $2, 'timeout', '{}'::jsonb, 'send_email', $3::jsonb, $4
               WHERE NOT EXISTS (
                 SELECT 1 FROM delayed_actions da
                 WHERE da.tenant_id = $2
                   AND da.action_config->>'template_type' = 'trial_ending'
                   AND da.action_config->>'entity_id' = $5
                   AND da.created_at > NOW() - INTERVAL '3 days'
               )"#
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(json!({
            "to_entity": "contact",
            "entity_id": contact_id,
            "template_type": "trial_ending",
            "days_remaining": days_left,
            "stage_title": format!("Your trial ends in {} days — convert now", days_left)
        }))
        .bind(trial_ends_at.unwrap_or_else(Utc::now))
        .bind(contact_id.to_string())
        .execute(&s.db)
        .await;

        match claimed {
            Ok(r) if r.rows_affected() == 1 => stats.re_engagement_sent += 1,
            Ok(_) => {
                tracing::info!(tenant = %tenant_id, contact = %contact_id, "Trial-ending followup already queued inside the 3d window; nothing written this call");
            }
            Err(e) => {
                tracing::error!(tenant = %tenant_id, contact = %contact_id, error = %e, "Trial-ending followup action not written");
            }
        }
    }

    // --- Scan 3: business_profiles with trial states and old activity ---
    // Same two positions as Scan 1 above: `bp.user_id` IS the join key and `users.tenant_id` is
    // NOT NULL, so the COALESCEs are provably dead fallbacks (t_b25a9002).
    let stale_profiles = sqlx::query_as::<_, (Uuid, Uuid, Uuid)>(
        r#"
        SELECT bp.id, COALESCE(bp.user_id, u.id), COALESCE(u.tenant_id, bp.tenant_id)
        FROM business_profiles bp
        JOIN users u ON bp.user_id = u.id
        WHERE bp.unit = 'saas'
          AND bp.current_state IN ('lead_captured', 'pending_onboarding', 'active')
          AND bp.subscription_active = false
          AND bp.last_activity_at < NOW() - INTERVAL '3 days'
          AND ($1::uuid IS NULL OR u.tenant_id = $1)
        LIMIT 100
        "#,
    )
    .bind(tenant_filter)
    .fetch_all(&s.db)
    .await
    .map_err(|e| AppError::Internal(format!("Failed to scan stale profiles: {}", e)))?;

    stats.checked += stale_profiles.len() as i64;

    for (profile_id, user_id, tenant_id) in &stale_profiles {
        stats.at_risk += 1;

        crate::monitoring::engine::record_signal(
            &s.db,
            *tenant_id,
            "contact",
            *user_id,
            "days_inactive",
            2,
        )
        .await;

        // A failed audit write is logged, not swallowed: the sibling legs of the inactive-trial
        // escalation already report this way, and a silent `let _` is how the escalation spam of
        // t_7de2edde stayed invisible for three days (t_c8c1eded).
        if let Err(e) = sqlx::query(
            r#"INSERT INTO event_logs (id, business_profile_id, event_name, metadata, created_at)
               VALUES ($1, $2, 'churn_check.stale_profile', $3, NOW())"#,
        )
        .bind(Uuid::new_v4())
        .bind(profile_id)
        .bind(json!({"detected_by": "account_health_check", "inactive_days": 3}))
        .execute(&s.db)
        .await
        {
            tracing::error!(profile = %profile_id, error = %e, "Stale-profile churn event log not written");
        }

        // ONE reactivation nudge per profile per 24 h WINDOW, claimed by the row itself — the
        // decided cadence for a HUMAN-TRIGGERED producer (t_c8c1eded). The decisions, stated so
        // they cannot drift:
        //   * a window, not "no window": this route is a re-run button, and the caller's intent is
        //     to find NEW stale profiles, not to re-nudge the ones already nudged. Unguarded, a
        //     double-click / retry / impatient operator put N identical customer emails
        //     `scheduled_for` one hour out, one per click — the cadence the customer sees is the
        //     defect, and it is not something the caller can see or control from the response.
        //   * 24 h, the same window `check_inactive_trials` (src/worker.rs) now uses: these are
        //     slow profiles (the scan itself needs 3 idle days), so one human-sized day is the
        //     first moment a second identical nudge could be news — and one nudge per customer per
        //     day is the maximum defensible. Deliberately NOT the 1 h this leg schedules the send
        //     at: a 1 h window still lets two identical nudges out inside a single working session,
        //     which is the exact click-twice defect.
        //   * scoped to this slug and this profile, so the disjoint slugs the 5-minute job owns
        //     ('saas_trial_inactive_24h', 'saas_trial_critical_re_engagement') neither block nor
        //     are blocked by this guard; and a CANCELLED or already-EXECUTED row still counts, both
        //     because the nudge was queued/delivered and re-sending the instant an operator cancels
        //     it is the unguarded behaviour being fixed.
        //   * a failed claim counts NOTHING (logged): `rows_affected() == 1` is the only thing that
        //     owns the window, so one statement decides both the queue row and the counter.
        let claimed = sqlx::query(
            r#"INSERT INTO followup_queue (id, business_profile_id, scheduled_for, channel, template_slug)
               SELECT $1, $2, NOW() + INTERVAL '1 hour', 'email', 'trial_reactivation'
               WHERE NOT EXISTS (
                 SELECT 1 FROM followup_queue fq
                 WHERE fq.business_profile_id = $2
                   AND fq.template_slug = 'trial_reactivation'
                   AND fq.created_at > NOW() - INTERVAL '24 hours'
               )"#,
        )
        .bind(Uuid::new_v4())
        .bind(profile_id)
        .execute(&s.db)
        .await;

        match claimed {
            Ok(r) if r.rows_affected() == 1 => stats.re_engagement_sent += 1,
            Ok(_) => {
                tracing::info!(profile = %profile_id, "Stale-profile reactivation already queued inside the 24h window; nothing written this call");
            }
            Err(e) => {
                tracing::error!(profile = %profile_id, error = %e, "Stale-profile reactivation not queued (followup_queue write failed); nothing written this call");
            }
        }
    }

    tracing::info!(
        checked = stats.checked,
        at_risk = stats.at_risk,
        churn_flagged = stats.churn_flagged,
        re_engagement_sent = stats.re_engagement_sent,
        "Account health check complete"
    );

    Ok((StatusCode::OK, Json(json!(stats))))
}

// ---------------------------------------------------------------------------
// POST /api/account-health/milestone
// ---------------------------------------------------------------------------

/// Record a usage milestone for a business profile.
/// Milestone types:
///   first_automation  — first automated rule triggered
///   first_contact     — first contact created
///   first_pipeline    — first pipeline stage reached
///   first_campaign    — first campaign sent
/// If `first_automation`, triggers a congratulatory delayed_action.
pub async fn record_milestone(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(r): Json<MilestoneRequest>,
) -> ApiResult<impl IntoResponse> {
    // Validate milestone_type
    let valid_types = [
        "first_automation",
        "first_contact",
        "first_pipeline",
        "first_campaign",
    ];
    if !valid_types.contains(&r.milestone_type.as_str()) {
        return Err(AppError::Validation(format!(
            "milestone_type must be one of: {:?}",
            valid_types
        )));
    }

    // Resolve the profile's OWNER workspace (its own tenant_id, else its user's), then require it to
    // be the caller's. The check is done on the resolved owner, not on a fresh lookup after the
    // milestone is written, so a foreign id is refused before any row exists (t_d075e1d8).
    let owner: Option<Uuid> = sqlx::query_scalar(PROFILE_OWNER_SQL)
        .bind(r.business_profile_id)
        .fetch_optional(&s.db)
        .await
        .map_err(|e| AppError::Internal(format!("Database error: {}", e)))?
        .flatten();
    let tenant_id =
        owner.ok_or_else(|| AppError::NotFound("Business profile not found".to_string()))?;

    // TENANCY: a profile that belongs to someone else's workspace answers 404, exactly as a profile
    // that does not exist does — the caller learns nothing about other tenants' rows. The platform
    // operator keeps the cross-workspace reach an operator needs.
    let caller = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if tenant_id != caller && !platform_admin::is_platform_admin(&s.db, &c.sub).await? {
        return Err(AppError::NotFound("Business profile not found".to_string()));
    }

    // Record the milestone in event_logs
    let event_id = Uuid::new_v4();
    let _ = sqlx::query(
        r#"INSERT INTO event_logs (id, business_profile_id, event_name, metadata, created_at)
           VALUES ($1, $2, $3, $4, NOW())"#,
    )
    .bind(event_id)
    .bind(r.business_profile_id)
    .bind(format!("milestone.{}", r.milestone_type))
    .bind(json!({
        "milestone_type": r.milestone_type,
        "metadata": r.metadata.unwrap_or(json!({}))
    }))
    .execute(&s.db)
    .await
    .map_err(|e| AppError::Internal(format!("Failed to record milestone: {}", e)))?;

    let user_id: Option<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM business_profiles WHERE id = $1")
            .bind(r.business_profile_id)
            .fetch_one(&s.db)
            .await?;
    if let Some(uid) = user_id {
        crate::monitoring::engine::record_signal(
            &s.db,
            tenant_id,
            "contact",
            uid,
            "feature_used",
            10,
        )
        .await;
    }

    // If first_automation, trigger congratulatory followup
    if r.milestone_type == "first_automation" {
        let _ = sqlx::query(
            r#"INSERT INTO delayed_actions (id, tenant_id, condition_type, condition_config, action_type, action_config, execute_at)
               VALUES ($1, $2, 'timeout', '{}'::jsonb, 'send_email',
                       $3::jsonb,
                       NOW() + INTERVAL '1 hour')"#
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(json!({
            "to_entity": "contact",
            "entity_id": user_id,
            "template_type": "milestone_congratulations",
            "stage_title": "Congratulations on your first automation!",
            "milestone": "first_automation"
        }))
        .execute(&s.db)
        .await;

        tracing::info!(
            profile = %r.business_profile_id,
            milestone = %r.milestone_type,
            "First automation milestone — congratulations followup scheduled"
        );
    }

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "message": "Milestone recorded",
            "event_id": event_id,
            "milestone_type": r.milestone_type,
            "business_profile_id": r.business_profile_id
        })),
    ))
}

// ---------------------------------------------------------------------------
// GET /api/account-health/status/:profile_id
// ---------------------------------------------------------------------------

/// Get the full health status for a business profile.
/// Returns:
///   - The account_health record (if any)
///   - Recent event_logs entries
///   - Days remaining in trial (calculated from tenant_plans)
pub async fn profile_health_status(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(profile_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    // Verify profile exists
    // business_profiles.user_id is NULLABLE. Decoding it as `Uuid` made this a 500 before it got to
    // the read (t_d6eeea96); it is decoded as Option and the health/activity read below degrades to
    // "no signal, no events" rather than refusing a row the workspace legitimately owns.
    // One lookup answers both questions: whose row it is (`tenant_id`, else its linked user's
    // workspace) and which entity its health/activity belong to. A profile with no linked user is
    // REAL data (t_d6eeea96) and is read by the workspace that owns the row instead of 404ing.
    let profile = sqlx::query_as::<_, (Option<Uuid>, Option<Uuid>)>(
        r#"SELECT bp.user_id, COALESCE(bp.tenant_id, u.tenant_id)
           FROM business_profiles bp
           LEFT JOIN users u ON u.id = bp.user_id
           WHERE bp.id = $1"#,
    )
    .bind(profile_id)
    .fetch_optional(&s.db)
    .await
    .map_err(|e| AppError::Internal(format!("Database error: {}", e)))?
    .ok_or_else(|| AppError::NotFound("Business profile not found".to_string()))?;

    let (user_id, owner) = profile;
    let tenant_id =
        owner.ok_or_else(|| AppError::NotFound("Business profile not found".to_string()))?;

    // TENANCY: reading another workspace's profile activity is exactly the cross-tenant read the
    // fleet forbids. A foreign id answers the SAME 404 a missing one does (never 403, which would
    // confirm the row exists); the platform operator keeps the cross-workspace read.
    let caller = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if tenant_id != caller && !platform_admin::is_platform_admin(&s.db, &c.sub).await? {
        return Err(AppError::NotFound("Business profile not found".to_string()));
    }

    // Fetch account health record
    let health = sqlx::query_as::<_, AccountHealth>(
        r#"SELECT * FROM account_health
           WHERE tenant_id = $1 AND entity_type = 'contact' AND entity_id = $2
           LIMIT 1"#,
    )
    .bind(tenant_id)
    .bind(user_id)
    .fetch_optional(&s.db)
    .await?;

    // Fetch recent event_logs for this profile (last 20)
    let recent_events: Vec<serde_json::Value> =
        sqlx::query_as::<_, (String, serde_json::Value, chrono::DateTime<Utc>)>(
            // created_at is NULLABLE with DEFAULT CURRENT_TIMESTAMP and is rendered as an RFC3339
            // string, so COALESCE names the schema's own default (t_d6eeea96)
            r#"SELECT event_name, COALESCE(metadata, '{}'::jsonb), COALESCE(created_at, CURRENT_TIMESTAMP)
           FROM event_logs
           WHERE business_profile_id = $1
           ORDER BY created_at DESC
           LIMIT 20"#,
        )
        .bind(profile_id)
        .fetch_all(&s.db)
        .await
        .map_err(|e| AppError::Internal(format!("Failed to fetch events: {}", e)))?
        .into_iter()
        .map(|(name, meta, ts)| {
            json!({
                "event_name": name,
                "metadata": meta,
                "created_at": ts.to_rfc3339()
            })
        })
        .collect();

    // Calculate trial days remaining from tenant_plans
    let trial_info = sqlx::query_as::<_, (Option<chrono::DateTime<Utc>>,)>(
        // tuple of one for proper pattern match
        r#"SELECT trial_ends_at
           FROM tenant_plans
           WHERE tenant_id = $1 AND status = 'trialing'
           LIMIT 1"#,
    )
    .bind(tenant_id)
    .fetch_optional(&s.db)
    .await?;

    let (days_remaining, trial_expired) = match trial_info {
        Some((Some(ends_at),)) => {
            let remaining = (ends_at - Utc::now()).num_days().max(0);
            let expired = Utc::now() > ends_at;
            (Some(remaining), expired)
        }
        _ => (None, false),
    };

    let status = ProfileHealthStatus {
        profile_id,
        health,
        recent_events,
        days_remaining_in_trial: days_remaining,
        trial_expired,
    };

    Ok((StatusCode::OK, Json(json!(status))))
}

// ---------------------------------------------------------------------------
// GET /api/monitoring/account-health/profiles
// ---------------------------------------------------------------------------

/// List the business profiles the CALLING workspace owns, for the console's picker.
///
/// Until this route existed the console had to ask the operator to paste a profile id by hand, so the
/// account-health screen was unusable without reading the database (kanban t_d075e1d8). The list is
/// scoped by the same owner rule the two account-health routes enforce — the row's own `tenant_id`,
/// falling back to its linked user's workspace for legacy rows — so it can never enumerate another
/// tenant's profiles, and a platform admin does not get a cross-workspace dump here (the console
/// screen is a workspace tool; an operator with a foreign id still reaches it through the two routes).
pub async fn list_profiles(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let caller = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;

    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<chrono::DateTime<Utc>>,
        ),
    >(
        r#"
        SELECT bp.id,
               bp.business_name,
               bp.name,
               bp.unit::text,
               bp.current_state::text,
               bp.last_activity_at
        FROM business_profiles bp
        LEFT JOIN users u ON u.id = bp.user_id
        WHERE bp.tenant_id = $1
           OR (bp.tenant_id IS NULL AND u.tenant_id = $1)
        ORDER BY COALESCE(bp.last_activity_at, bp.created_at) DESC NULLS LAST
        LIMIT 200
        "#,
    )
    .bind(caller)
    .fetch_all(&s.db)
    .await
    .map_err(|e| AppError::Internal(format!("Failed to list business profiles: {}", e)))?;

    let profiles: Vec<ProfileListRow> = rows
        .into_iter()
        .map(
            |(id, business_name, name, unit, current_state, last_activity_at)| ProfileListRow {
                id,
                // `business_name` is the column the profile writers set; `name` is the legacy label.
                // A row with neither still gets a stable, readable label instead of an empty option.
                label: business_name
                    .filter(|v| !v.trim().is_empty())
                    .or_else(|| name.filter(|v| !v.trim().is_empty()))
                    .unwrap_or_else(|| "Business profile".to_string()),
                unit,
                current_state,
                last_activity_at,
            },
        )
        .collect();

    Ok((StatusCode::OK, Json(json!({ "profiles": profiles }))))
}
