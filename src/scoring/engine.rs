//! The ONE lead-scoring engine (reused, never duplicated).
//!
//! RANGE: every contact scores 0-100 = FIT (max 30) + ENGAGEMENT (max 70).
//!   FIT   — valid email, valid phone, in your service area, wants something you sell.
//!   ENGAGEMENT — the rule book `score_rules` (booking +30, quote request +25, reply +20,
//!                pricing click +12, survey click +5, missed appointment -15, ...).
//! BANDS: Hot >= 70, Warm 40-69, Cool 15-39, Cold < 15.
//! POINTS FADE: a history row counts fully for 14 days, half until day 30, zero after — so the
//!   engagement half is RECOMPUTED from `score_history` on every write and every read, never a
//!   stored running total that could not fade.
//! READY NOW: a booking, a quote request or a call shows HOT for 72 hours whatever the score.
//! CLICKS: capped at 25 points per rolling 30 days; email opens score ZERO.

use super::models::*;
use sqlx::PgPool;
use std::collections::HashMap;
use std::time::Duration;
use uuid::Uuid;

/// One scoring event. `dedupe` is the idempotency key written to `score_history.dedupe_key`
/// (unique per tenant): the same key twice scores once — one click per contact per link per day,
/// one completion per completed link.
pub struct ScoreEvent<'a> {
    pub event_type: &'a str,
    pub reason: Option<&'a str>,
    pub dedupe: Option<String>,
}

impl<'a> ScoreEvent<'a> {
    pub fn new(event_type: &'a str) -> Self {
        Self {
            event_type,
            reason: None,
            dedupe: None,
        }
    }
}

/// Resolve a contact inside the caller's tenant, or `NotFound`.
async fn require_tenant_contact(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<(), crate::errors::AppError> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM contacts WHERE id=$1 AND tenant_id=$2")
            .bind(contact_id)
            .bind(tenant_id)
            .fetch_optional(db)
            .await?;
    if found.is_none() {
        return Err(crate::errors::AppError::NotFound(format!(
            "Contact {contact_id} not found"
        )));
    }
    Ok(())
}

/// Calculate score for a contact based on an event type — the plain door every existing call site
/// already uses. One event, one rule book lookup, no idempotency key.
pub async fn calculate_score(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    event_type: &str,
) -> Result<Score, crate::errors::AppError> {
    calculate_score_event(db, tenant_id, contact_id, ScoreEvent::new(event_type)).await
}

/// Score one event: apply the workspace's active rules for it, write history, recompute the
/// contact's FIT + decayed ENGAGEMENT, and move the band. Returns the contact's new score row.
pub async fn calculate_score_event(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    ev: ScoreEvent<'_>,
) -> Result<Score, crate::errors::AppError> {
    require_tenant_contact(db, tenant_id, contact_id).await?;

    // Recompute first: the previous total is what history's previous_score names, and decay may
    // have moved it since the last event.
    let before = refresh_score(db, tenant_id, contact_id).await?;

    // THE SPEC: email opens score ZERO. The call sites no longer fire it; the engine refuses it
    // too, so a hand-written rule for it can never inflate a score.
    if scores_zero(ev.event_type) {
        return Ok(before);
    }

    // One click per contact per link per day (and one completion per completed link) — the key is
    // claimed in `score_history.dedupe_key`; a repeat is a no-op, not a second award.
    if let Some(key) = ev.dedupe.as_deref() {
        let seen: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM score_history WHERE tenant_id=$1 AND dedupe_key=$2)",
        )
        .bind(tenant_id)
        .bind(key)
        .fetch_one(db)
        .await?;
        if seen {
            return Ok(before);
        }
    }

    let rules = sqlx::query_as::<_, ScoreRule>(
        "SELECT * FROM score_rules WHERE tenant_id=$1 AND event_type=$2 AND is_active=true ORDER BY created_at",
    )
    .bind(tenant_id)
    .bind(ev.event_type)
    .fetch_all(db)
    .await?;
    if rules.is_empty() {
        return Ok(before);
    }

    // CLICKS ARE CAPPED at 25 points per rolling 30 days, across every click event.
    let mut click_room = CLICK_CAP_POINTS;
    if is_click_event(ev.event_type) {
        let used: f64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(points),0)::float8 FROM score_history \
              WHERE tenant_id=$1 AND contact_id=$2 AND points > 0 \
                AND event_type IN ('link_clicked','pricing_click','survey_click') \
                AND created_at > now() - make_interval(secs => $3)",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .bind(CLICK_CAP_SECS as f64)
        .fetch_one(db)
        .await?;
        click_room = (CLICK_CAP_POINTS - used as i32).max(0);
    }

    let mut claimed_dedupe = false;
    let mut inserted: Vec<Uuid> = Vec::new();
    for rule in &rules {
        let raw = if rule.direction == "subtract" {
            -rule.points.abs()
        } else {
            rule.points.abs()
        };
        let mut pts = raw;
        if is_click_event(ev.event_type) && pts > 0 {
            let take = pts.min(click_room);
            click_room -= take;
            pts = take;
        }
        if pts == 0 {
            continue;
        }
        let label = ev.reason.unwrap_or(rule.name.as_str());
        let reason = format!("{label}, {:+}", pts);
        let dedupe = if claimed_dedupe {
            None
        } else {
            ev.dedupe.as_deref()
        };
        let hid = Uuid::new_v4();
        let ins = sqlx::query(
            "INSERT INTO score_history \
                (id, tenant_id, contact_id, rule_id, event_type, points, previous_score, new_score, reason, dedupe_key) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        )
        .bind(hid)
        .bind(tenant_id)
        .bind(contact_id)
        .bind(rule.id)
        .bind(ev.event_type)
        .bind(pts)
        .bind(before.total_score)
        .bind(before.total_score)
        .bind(&reason)
        .bind(dedupe)
        .execute(db)
        .await;
        match ins {
            Ok(_) => {
                claimed_dedupe = true;
                inserted.push(hid);
            }
            // A concurrent duplicate of the same dedupe key (two clicks racing): this one is a no-op.
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => return Ok(before),
            Err(e) => return Err(e.into()),
        }
    }
    if !claimed_dedupe {
        // Every rule was capped/zero: nothing to award, nothing to fade.
        return Ok(before);
    }

    // A booking / quote request / call makes the contact READY NOW: HOT for 72 hours.
    let ready = makes_ready_now(ev.event_type);
    let after = refresh_with(db, tenant_id, contact_id, Some(ev.event_type), ready).await?;

    // The history rows just written name the real previous / new totals.
    let _ = sqlx::query(
        "UPDATE score_history SET previous_score=$1, new_score=$2 \
          WHERE tenant_id=$3 AND contact_id=$4 AND id = ANY($5)",
    )
    .bind(before.total_score)
    .bind(after.total_score)
    .bind(tenant_id)
    .bind(contact_id)
    .bind(&inserted)
    .execute(db)
    .await;

    crate::milestones::service::on_score(
        db,
        tenant_id,
        contact_id,
        before.total_score,
        after.total_score,
    )
    .await;

    // A HOT LEAD BECOMES A JOB (kanban t_97689541): one follow-up task when THIS event carried the
    // contact across the workspace's hot-lead bar. Logged, never fails the score write.
    if let Err(e) = crate::tasks::writer::generate_hot_lead_task(
        db,
        tenant_id,
        contact_id,
        before.total_score,
        after.total_score,
    )
    .await
    {
        tracing::warn!(tenant = %tenant_id, contact = %contact_id, error = %e,
            "the hot-lead follow-up task could not be created; the score itself was saved");
    }

    // MOVING INTO A BAND CAN START AN AUTOMATION (ScoreChanged rules + thresholds + webhooks).
    if before.category != after.category {
        // THE CANVAS HEARS THE BAND MOVE (Card 22, INSTALL.md step 5).
        crate::canvas_host::fire_score_band(
            tenant_id,
            contact_id,
            Some(before.category.clone()),
            after.category.clone(),
        )
        .await;
        crate::automation::engine::fire_score_trigger(
            db,
            tenant_id,
            contact_id,
            after.total_score,
            &after.category,
        )
        .await;
        let _ = apply_thresholds(
            db,
            tenant_id,
            contact_id,
            after.total_score,
            &after.category,
        )
        .await;
        let _ = fire_scoring_webhooks(
            db,
            tenant_id,
            contact_id,
            after.total_score,
            &after.category,
        )
        .await;
    }

    // A SCORE CHANGE MOVES BEHAVIOUR LISTS (kanban t_d88caea0).
    crate::lists::evaluator::refresh_dynamic_lists(db, tenant_id).await;

    Ok(after)
}

/// Manual points from an automation `scoring.update` action: one history row, the same recompute.
/// `source` names the row in the reasons list ("Automation" when the caller does not say).
pub async fn add_manual_points(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    points: i32,
    source: &str,
) -> Result<Score, crate::errors::AppError> {
    require_tenant_contact(db, tenant_id, contact_id).await?;
    let before = refresh_score(db, tenant_id, contact_id).await?;
    if points == 0 {
        return Ok(before);
    }
    let hid = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO score_history \
            (id, tenant_id, contact_id, event_type, points, previous_score, new_score, reason) \
         VALUES ($1,$2,$3,'automation',$4,$5,$5,$6)",
    )
    .bind(hid)
    .bind(tenant_id)
    .bind(contact_id)
    .bind(points)
    .bind(before.total_score)
    .bind(format!("{source}, {:+}", points))
    .execute(db)
    .await?;
    let after = refresh_with(db, tenant_id, contact_id, Some("automation"), false).await?;
    let _ = sqlx::query(
        "UPDATE score_history SET previous_score=$1, new_score=$2 \
          WHERE tenant_id=$3 AND contact_id=$4 AND id = $5",
    )
    .bind(before.total_score)
    .bind(after.total_score)
    .bind(tenant_id)
    .bind(contact_id)
    .bind(hid)
    .execute(db)
    .await;
    if before.category != after.category {
        crate::canvas_host::fire_score_band(
            tenant_id,
            contact_id,
            Some(before.category.clone()),
            after.category.clone(),
        )
        .await;
        crate::automation::engine::fire_score_trigger(
            db,
            tenant_id,
            contact_id,
            after.total_score,
            &after.category,
        )
        .await;
    }
    Ok(after)
}

/// Recompute a contact's score from its own history (decay included) and the FIT signals, without
/// writing history. Called on every read so a fading score is never a stale stored number.
pub async fn refresh_score(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<Score, crate::errors::AppError> {
    ensure_score_record(db, tenant_id, contact_id).await?;
    refresh_with(db, tenant_id, contact_id, None, false).await
}

async fn refresh_with(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    last_event: Option<&str>,
    ready: bool,
) -> Result<Score, crate::errors::AppError> {
    // 1. FIT (max 30) — recomputed from the contact + the workspace's own business profile.
    let (fit, fit_reason, signals) = compute_fit(db, tenant_id, contact_id).await?;
    let _ = sqlx::query("DELETE FROM fit_scores WHERE tenant_id=$1 AND contact_id=$2")
        .bind(tenant_id)
        .bind(contact_id)
        .execute(db)
        .await;
    let _ = sqlx::query(
        "INSERT INTO fit_scores (tenant_id, contact_id, points, reason, signals) VALUES ($1,$2,$3,$4,$5)",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(fit)
    .bind(&fit_reason)
    .bind(&signals)
    .execute(db)
    .await;

    // 2. ENGAGEMENT (max 70) — every history row fades: full 14 days, half until 30, zero after.
    let rows: Vec<(i32, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT points, created_at FROM score_history WHERE tenant_id=$1 AND contact_id=$2",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_all(db)
    .await?;
    let now = chrono::Utc::now();
    let engagement_raw: i32 = rows
        .iter()
        .map(|(p, t)| decayed_points(*p, (now - *t).num_seconds().max(0)))
        .sum();
    let engagement = engagement_raw.clamp(0, ENGAGEMENT_MAX);
    let total = total_from_parts(fit, engagement);

    // 3. READY NOW — a booking / quote request / call holds HOT for 72 hours whatever the score.
    let current_ready: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT ready_until FROM scores WHERE tenant_id=$1 AND contact_id=$2")
            .bind(tenant_id)
            .bind(contact_id)
            .fetch_optional(db)
            .await?
            .flatten();
    let mut ready_until = current_ready;
    if ready {
        let until = now + chrono::Duration::hours(READY_HOURS);
        if ready_until.map(|r| r < until).unwrap_or(true) {
            ready_until = Some(until);
        }
    }
    let is_ready = ready_until.map(|r| r > now).unwrap_or(false);
    let category = if is_ready {
        "hot".to_string()
    } else {
        band_for(total).to_string()
    };

    let updated = sqlx::query_as::<_, Score>(
        "UPDATE scores SET total_score=$1, category=$2, fit_score=$3, engagement_score=$4, \
                ready_until=$5, \
                last_event_type=COALESCE($6, last_event_type), \
                last_event_at=CASE WHEN $6::text IS NULL THEN last_event_at ELSE NOW() END, \
                updated_at=NOW() \
          WHERE tenant_id=$7 AND contact_id=$8 RETURNING *",
    )
    .bind(total)
    .bind(&category)
    .bind(fit)
    .bind(engagement)
    .bind(ready_until)
    .bind(last_event)
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_one(db)
    .await?;

    // The contact's own columns are the copy the list screens read.
    let _ =
        sqlx::query("UPDATE contacts SET score=$1, score_category=$2 WHERE id=$3 AND tenant_id=$4")
            .bind(total)
            .bind(&category)
            .bind(contact_id)
            .bind(tenant_id)
            .execute(db)
            .await;

    Ok(updated)
}

/// FIT out of 30: valid email +10, valid phone +10, in your service area +5, wants something
/// you sell +5. Every signal is read from the contact and the workspace's own business profile —
/// never from a hard-coded tenant.
async fn compute_fit(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<(i32, String, serde_json::Value), crate::errors::AppError> {
    let contact: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT email, phone, city, state, country FROM contacts WHERE id=$1 AND tenant_id=$2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let (email, phone, city, state, country) = contact.unwrap_or((None, None, None, None, None));

    let email_ok = email
        .as_deref()
        .map(|e| {
            let e = e.trim();
            let low = e.to_ascii_lowercase();
            let at = e.split('@').count() == 2;
            let dot = e
                .rsplit('@')
                .next()
                .map(|d| d.contains('.'))
                .unwrap_or(false);
            at && dot
                && !low.ends_with(".invalid")
                && !low.ends_with("example.com")
                && !low.ends_with("example.org")
        })
        .unwrap_or(false);
    let phone_ok = phone
        .as_deref()
        .map(|p| p.chars().filter(|c| c.is_ascii_digit()).count() >= 7)
        .unwrap_or(false);

    // In your service area: the contact's city / state / country agrees with the workspace's own
    // business profile on any field the profile fills.
    let profile: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT city, region, country FROM tenant_business_profile WHERE tenant_id=$1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let (p_city, p_region, p_country) = profile.unwrap_or((None, None, None));
    let eq = |a: &Option<String>, b: &Option<String>| {
        a.as_deref().map(|x| !x.trim().is_empty()).unwrap_or(false)
            && b.as_deref()
                .map(|y| {
                    !y.trim().is_empty()
                        && y.trim()
                            .eq_ignore_ascii_case(a.as_deref().unwrap_or("").trim())
                })
                .unwrap_or(false)
    };
    let area_ok = eq(&p_city, &city) || eq(&p_region, &state) || eq(&p_country, &country);

    // Wants something you sell: there is an opportunity for them, or they have asked for a quote
    // or booked.
    let wants: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM opportunities WHERE tenant_id=$1 AND contact_id=$2) \
             OR EXISTS(SELECT 1 FROM score_history WHERE tenant_id=$1 AND contact_id=$2 \
                        AND event_type IN ('quote_requested','booking_completed'))",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_one(db)
    .await
    .unwrap_or(false);

    let mut parts: Vec<&str> = Vec::new();
    let mut pts = 0;
    if email_ok {
        pts += 10;
        parts.push("Valid email +10");
    }
    if phone_ok {
        pts += 10;
        parts.push("Valid phone +10");
    }
    if area_ok {
        pts += 5;
        parts.push("In your service area +5");
    }
    if wants {
        pts += 5;
        parts.push("Wants something you sell +5");
    }
    let reason = if parts.is_empty() {
        "No fit signals yet".to_string()
    } else {
        parts.join(", ")
    };
    let signals = serde_json::json!({
        "valid_email": email_ok,
        "valid_phone": phone_ok,
        "in_service_area": area_ok,
        "wants_what_you_sell": wants,
    });
    Ok((pts.min(FIT_MAX), reason, signals))
}

/// Apply the workspace's score thresholds to a contact that just crossed or landed in one.
pub async fn apply_thresholds(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    total_score: i32,
    _category: &str,
) -> Result<(), crate::errors::AppError> {
    let thresholds = sqlx::query_as::<_, ScoringThreshold>(
        "SELECT * FROM scoring_thresholds
         WHERE tenant_id = $1 AND is_active = true
         AND min_score <= $2 AND (max_score IS NULL OR max_score >= $2)",
    )
    .bind(tenant_id)
    .bind(total_score)
    .fetch_all(db)
    .await?;

    for t in &thresholds {
        match t.action.as_str() {
            "move_stage" => {
                let opp = sqlx::query_as::<_, (Uuid,)>(
                    "SELECT id FROM opportunities WHERE tenant_id = $1 AND contact_id = $2 AND pipeline_id = $3 LIMIT 1"
                )
                .bind(tenant_id)
                .bind(contact_id)
                .bind(t.pipeline_id)
                .fetch_optional(db)
                .await?;

                if let Some((opp_id,)) = opp {
                    sqlx::query(
                        "UPDATE opportunities SET stage_id = $1, updated_at = NOW() WHERE id = $2 AND tenant_id = $3"
                    )
                    .bind(t.target_stage_id)
                    .bind(opp_id)
                    .bind(tenant_id)
                    .execute(db)
                    .await?;
                }
            }
            "assign_tag" => {
                // DELIBERATELY NO TAG FAN-OUT (kanban t_56dddec2). This is a `scoring_thresholds`
                // ACTION executed by the evaluator, so firing `TagAdded` here would re-enter it.
                // See the rule on `crate::automation::engine::fire_tag_trigger`.
                if let Some(tag_name) = t.action_config.get("tag_name").and_then(|v| v.as_str()) {
                    if let Ok(Some((tag_id,))) = sqlx::query_as::<_, (Uuid,)>(
                        "SELECT id FROM tags WHERE tenant_id = $1 AND name = $2 LIMIT 1",
                    )
                    .bind(tenant_id)
                    .bind(tag_name)
                    .fetch_optional(db)
                    .await
                    {
                        let _ = sqlx::query(
                            "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id) VALUES ($1, $2, 'contact', $3, $4) ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING"
                        )
                        .bind(Uuid::new_v4())
                        .bind(tag_id)
                        .bind(contact_id)
                        .bind(tenant_id)
                        .execute(db)
                        .await;
                        // A campaign enrolment is not this evaluator (kanban t_e4e903cf): one
                        // enrolment row, no re-entry, so a tag applied by a score threshold starts
                        // the sequences that name it.
                        if let Err(e) = crate::campaigns::enrol::enrol_for_tag(
                            db, tenant_id, "contact", contact_id, tag_id,
                        )
                        .await
                        {
                            tracing::error!(tenant = %tenant_id, tag = %tag_id, error = %e,
                                "a score threshold's tag could not enrol the contact into its campaigns");
                        }
                    }
                }
            }
            _ => {}
        }
    }

    Ok(())
}

/// Fire configured webhooks when a score threshold is crossed.
pub async fn fire_scoring_webhooks(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    total_score: i32,
    _category: &str,
) {
    let webhooks = match sqlx::query_as::<_, ScoringWebhook>(
        "SELECT * FROM scoring_webhooks
         WHERE tenant_id = $1 AND is_active = true
         AND min_score <= $2 AND (max_score IS NULL OR max_score >= $2)",
    )
    .bind(tenant_id)
    .bind(total_score)
    .fetch_all(db)
    .await
    {
        Ok(w) => w,
        Err(_) => return,
    };

    if webhooks.is_empty() {
        return;
    }

    // Look up contact info for the payload
    let contact_info: Option<(String, Option<String>)> = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT CONCAT(first_name, ' ', last_name), email FROM contacts WHERE id = $1 AND tenant_id = $2"
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .unwrap_or(None);

    let (contact_name, contact_email) = contact_info.unwrap_or_else(|| ("Unknown".into(), None));

    for wh in &webhooks {
        let payload = serde_json::json!({
            "event": "score_threshold_crossed",
            "tenant_id": tenant_id,
            "contact_id": contact_id,
            "email": contact_email,
            "name": contact_name,
            "score": total_score,
            "category": _category,
            "timestamp": chrono::Utc::now(),
        });

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();

        let hdrs: HashMap<String, String> =
            serde_json::from_value(wh.headers.clone()).unwrap_or_default();

        let mut req = client.post(&wh.url).json(&payload);
        for (k, v) in &hdrs {
            req = req.header(k.as_str(), v.as_str());
        }

        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                let _ = sqlx::query(
                    "UPDATE scoring_webhooks SET last_fired_at = NOW(), failure_count = 0 WHERE id = $1"
                )
                .bind(wh.id)
                .execute(db)
                .await;
            }
            _ => {
                let _ = sqlx::query(
                    "UPDATE scoring_webhooks SET failure_count = failure_count + 1 WHERE id = $1",
                )
                .bind(wh.id)
                .execute(db)
                .await;
            }
        }
    }
}

/// The contact's score row, created at 0 (Cold) when it does not exist yet.
pub async fn ensure_score_record(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
) -> Result<Score, crate::errors::AppError> {
    require_tenant_contact(db, tenant_id, contact_id).await?;

    Ok(match sqlx::query_as::<_, Score>("SELECT * FROM scores WHERE tenant_id=$1 AND contact_id=$2")
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_optional(db)
        .await?
    {
        Some(s) => s,
        None => sqlx::query_as::<_, Score>(
            "INSERT INTO scores(id,tenant_id,contact_id,total_score,category,updated_at) VALUES($1,$2,$3,0,'cold',NOW()) RETURNING *"
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id)
        .bind(contact_id)
        .fetch_one(db)
        .await?,
    })
}
