//! Flawless Follow-Up — the sequence follows up differently depending on what the person DID.
//!
//! Until this file existed a campaign could only walk a fixed clock: step 1, wait, step 2, wait,
//! step 3 — the same mail to somebody who clicked every link and somebody who never opened a single
//! message. Opens and clicks were already recorded (`email_events`, written by the provider webhook)
//! and replies arrive in the shared inbox, but nothing read any of it to choose the next step.
//!
//! THE SHAPE (Steve Rosenbaum's Flawless Follow-Up): after a step is sent, wait a while, then look at
//! what the person actually did with THAT message and follow up on the branch that fits — a different
//! angle for somebody who opened but did not click, a shorter nudge for somebody who clicked, and a
//! plain "did you see this?" for silence. A reply stops everything: a human answered, so continuing to
//! sell is the one thing that must never happen.
//!
//! FOUR RULES, and each one is enforced here rather than by convention:
//!
//!  1. **One decision per contact per step, ever.** `email_campaign_branch_log` carries a unique
//!     `(enrolment_id, decision_step)`; the decision is written with `ON CONFLICT DO NOTHING`, so a
//!     re-delivered event, an overlapping tick or a retried webhook cannot move a contact twice.
//!  2. **A reply STOPS the sequence.** The stop is written here (`status = 'stopped'`,
//!     `stop_reason = 'replied'`) the moment inbound mail from that address arrives, and the runner
//!     never picks a stopped enrolment up again.
//!  3. **An opt-out always wins.** Checked by the runner before every send and by the enrolment writer
//!     before any row is created, so a campaign or account-level opt-out beats every branch.
//!  4. **Evidence, not a guess.** The decision is computed from the events stored against the exact
//!     message this step sent, and the events it saw are written into the log row beside it, so the
//!     per-contact timeline can say WHY the contact went that way.
//!
//! Nothing here sends mail. It decides where the existing runner goes next, which is why there is no
//! second sender to keep honest.

use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::campaigns::enrol::enrol_into_campaign;

/// Where the runner goes next after a decision point.
pub enum Decision {
    /// Send this step next (`current_step` becomes `next - 1`).
    Next(i32),
    /// End the sequence here, with this plain-English reason.
    Complete(String),
}

/// What the events said about one sent step.
struct Evidence {
    opened: i64,
    clicked: i64,
    last_event_at: Option<DateTime<Utc>>,
    window_from: DateTime<Utc>,
}

impl Evidence {
    fn observed(&self) -> &'static str {
        if self.clicked > 0 {
            "clicked"
        } else if self.opened > 0 {
            "opened"
        } else {
            "no_open"
        }
    }

    fn describe(&self, waited_hours: i64) -> String {
        let when = self
            .last_event_at
            .map(|t| format!(" (last one {})", t.format("%Y-%m-%d %H:%M UTC")))
            .unwrap_or_default();
        match self.observed() {
            "clicked" => format!(
                "Clicked a link {} time(s) after the step was sent{when}.",
                self.clicked
            ),
            "opened" => format!(
                "Opened the email {} time(s) but did not click a link{when}.",
                self.opened
            ),
            _ => format!(
                "No open and no click within {waited_hours} hour(s) of the step being sent."
            ),
        }
    }
}

/// Read the events recorded against the exact message `decision_step` sent to this contact.
async fn evidence(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
    contact_id: Uuid,
    decision_step: i32,
    fallback_from: DateTime<Utc>,
) -> Result<Evidence, sqlx::Error> {
    let sent: Option<(DateTime<Utc>, Uuid)> = sqlx::query_as(
        "SELECT coalesce(m.sent_at, m.created_at), m.id
           FROM outbound_messages m
          WHERE m.tenant_id = $1
            AND m.contact_id = $2
            AND m.channel = 'email'
            AND m.template_data->>'campaign_id' = $3
            AND m.template_data->>'step_order' = $4
          ORDER BY m.created_at DESC
          LIMIT 1",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(campaign_id.to_string())
    .bind(decision_step.to_string())
    .fetch_optional(db)
    .await?;

    let window_from = sent.as_ref().map(|(at, _)| *at).unwrap_or(fallback_from);

    let rows = sqlx::query_as::<_, (String, DateTime<Utc>)>(
        "SELECT ee.event, ee.occurred_at
           FROM email_events ee
           JOIN email_message_log ml
             ON ml.tenant_id = ee.tenant_id
            AND ml.provider_message_id = ee.provider_message_id
           JOIN outbound_messages om ON om.id = ml.outbound_message_id
          WHERE ee.tenant_id = $1
            AND om.contact_id = $2
            AND om.template_data->>'campaign_id' = $3
            AND om.template_data->>'step_order' = $4
            AND ee.event IN ('opened', 'clicked')
            AND ee.occurred_at >= $5
          ORDER BY ee.occurred_at",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .bind(campaign_id.to_string())
    .bind(decision_step.to_string())
    .bind(window_from)
    .fetch_all(db)
    .await
    .unwrap_or_default();

    let mut ev = Evidence {
        opened: 0,
        clicked: 0,
        last_event_at: None,
        window_from,
    };
    for (event, at) in rows {
        match event.as_str() {
            "clicked" => ev.clicked += 1,
            "opened" => ev.opened += 1,
            _ => {}
        }
        ev.last_event_at = Some(at);
    }

    // OUR OWN TRACKED LINK IS ALSO A CLICK (kanban t_8c8bdba2). Every link in the message is wrapped
    // into a signed per-recipient redirect that writes `link_clicks` — that row is a click on THIS
    // message, whether or not the provider's own click webhook ever fires. Counting it here is what
    // makes the `clicked` branch work on a transport that does not rewrite links itself.
    let clicks: Vec<DateTime<Utc>> = if let Some((_, message_id)) = sent {
        sqlx::query_scalar(
            "SELECT clicked_at FROM link_clicks
              WHERE tenant_id = $1 AND contact_id = $2 AND outbound_message_id = $3
                AND clicked_at >= $4
              ORDER BY clicked_at",
        )
        .bind(tenant_id)
        .bind(contact_id)
        .bind(message_id)
        .bind(window_from)
        .fetch_all(db)
        .await
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    for at in clicks {
        ev.clicked += 1;
        ev.last_event_at = Some(ev.last_event_at.map_or(at, |cur| cur.max(at)));
    }
    Ok(ev)
}

/// Decide and RECORD where this enrolment goes after `decision_step`.
///
/// The log row is the decision: when two callers race, the first insert wins and the second reads the
/// row that exists. That is what makes "one entry per contact per step" true under a retried webhook,
/// a double tick or a replayed event.
pub async fn decide(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
    enrolment_id: Uuid,
    contact_id: Uuid,
    decision_step: i32,
) -> Result<Decision, sqlx::Error> {
    // A decision already taken for this step is the answer — never a second one.
    let existing: Option<(String, Option<i32>)> = sqlx::query_as(
        "SELECT condition, next_step_order
           FROM email_campaign_branch_log
          WHERE enrolment_id = $1 AND decision_step = $2",
    )
    .bind(enrolment_id)
    .bind(decision_step)
    .fetch_optional(db)
    .await?;
    if let Some((condition, next)) = existing {
        if condition == "replied" {
            return Ok(Decision::Complete(
                "A person replied, so the sequence stopped.".to_string(),
            ));
        }
        return Ok(match next {
            Some(n) => Decision::Next(n),
            None => Decision::Complete("The branch ends the sequence.".to_string()),
        });
    }

    let branches = sqlx::query_as::<_, (String, Option<i32>, Option<String>)>(
        "SELECT condition, next_step_order, label
           FROM email_campaign_step_branches
          WHERE campaign_id = $1 AND step_order = $2",
    )
    .bind(campaign_id)
    .bind(decision_step)
    .fetch_all(db)
    .await?;

    // No branch rules on this step = the ordinary sequential path, exactly as before.
    if branches.is_empty() {
        return Ok(Decision::Next(decision_step + 1));
    }

    let started_at: Option<DateTime<Utc>> = sqlx::query_scalar::<_, DateTime<Utc>>(
        "SELECT started_at FROM email_campaign_enrollments WHERE id = $1",
    )
    .bind(enrolment_id)
    .fetch_optional(db)
    .await?;
    let waited_hours: i64 = sqlx::query_scalar::<_, Option<i32>>(
        "SELECT branch_wait_hours FROM email_campaign_steps
          WHERE campaign_id = $1 AND step_order = $2",
    )
    .bind(campaign_id)
    .bind(decision_step)
    .fetch_optional(db)
    .await?
    .flatten()
    .unwrap_or(0) as i64;

    let ev = evidence(
        db,
        tenant_id,
        campaign_id,
        contact_id,
        decision_step,
        started_at.unwrap_or_else(Utc::now),
    )
    .await?;

    // Priority: what they clicked beats what they merely opened; nothing at all is the last arm. A
    // response with no rule of its own falls back to the broader one (a click is also an open), so a
    // campaign that only configures "opened" and "silence" still behaves sensibly for a clicker.
    let mut chosen = ev.observed();
    let mut chosen_row = branches.iter().find(|(c, _, _)| c == chosen);
    if chosen_row.is_none() && chosen == "clicked" {
        chosen = "opened";
        chosen_row = branches.iter().find(|(c, _, _)| c == chosen);
    }
    let Some((condition, next_step, label)) = chosen_row else {
        // No rule matches what happened: fall through to the next step in order rather than guess.
        return Ok(Decision::Next(decision_step + 1));
    };

    // A branch may point forwards only: a target at or behind the decision step is a loop, and a loop
    // in a mail sequence is a mailbox full of the same message.
    let next = next_step.filter(|n| *n > decision_step);

    let reason = ev.describe(waited_hours);
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO email_campaign_branch_log
             (tenant_id, campaign_id, enrolment_id, contact_id, decision_step, condition,
              next_step_order, reason, evidence)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (enrolment_id, decision_step) DO NOTHING
         RETURNING id",
    )
    .bind(tenant_id)
    .bind(campaign_id)
    .bind(enrolment_id)
    .bind(contact_id)
    .bind(decision_step)
    .bind(condition)
    .bind(next)
    .bind(&reason)
    .bind(json!({
        "opened": ev.opened,
        "clicked": ev.clicked,
        "branch_label": label,
        "waited_hours": waited_hours,
        "window_from": ev.window_from,
        "last_event_at": ev.last_event_at,
    }) as Value)
    .fetch_optional(db)
    .await?;

    if inserted.is_none() {
        // Another caller decided first. Read their decision; do not make a second one.
        let existing: Option<(String, Option<i32>)> = sqlx::query_as(
            "SELECT condition, next_step_order FROM email_campaign_branch_log
              WHERE enrolment_id = $1 AND decision_step = $2",
        )
        .bind(enrolment_id)
        .bind(decision_step)
        .fetch_optional(db)
        .await?;
        if let Some((c, n)) = existing {
            if c == "replied" {
                return Ok(Decision::Complete(
                    "A person replied, so the sequence stopped.".to_string(),
                ));
            }
            return Ok(match n {
                Some(n) => Decision::Next(n),
                None => Decision::Complete("The branch ends the sequence.".to_string()),
            });
        }
    }

    Ok(match next {
        Some(n) => Decision::Next(n),
        None => Decision::Complete(reason),
    })
}

/// A human answered. Stop every live sequence this person is in, and record WHY.
///
/// Called from the inbound-mail path (the shared inbox), because a reply is not something the sending
/// provider knows about — it is mail coming back. Returns how many enrolments were stopped.
pub async fn stop_for_reply(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
) -> Result<usize, sqlx::Error> {
    let addr = address.trim().to_lowercase();
    if !addr.contains('@') {
        return Ok(0);
    }

    let contacts = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM contacts
          WHERE tenant_id = $1 AND lower(trim(email)) = $2 AND coalesce(is_active, true) = true",
    )
    .bind(tenant_id)
    .bind(&addr)
    .fetch_all(db)
    .await?;

    let mut stopped = 0usize;
    for contact_id in contacts {
        let live = sqlx::query_as::<_, (Uuid, Uuid, i32, Option<i32>)>(
            "SELECT e.id, e.campaign_id, e.current_step, e.branch_from_step
               FROM email_campaign_enrollments e
               JOIN email_campaigns c ON c.id = e.campaign_id
              WHERE e.entity_type = 'contact' AND e.entity_id = $1
                AND e.status = 'active' AND c.tenant_id = $2",
        )
        .bind(contact_id)
        .bind(tenant_id)
        .fetch_all(db)
        .await?;

        for (enrolment_id, campaign_id, current_step, branch_from) in live {
            let decision_step = branch_from.unwrap_or(current_step);
            let _ = sqlx::query(
                "UPDATE email_campaign_enrollments
                    SET status = 'stopped', stop_reason = 'replied', completed_at = now(),
                        branch_from_step = NULL, next_send_at = NULL
                  WHERE id = $1 AND status = 'active'",
            )
            .bind(enrolment_id)
            .execute(db)
            .await;
            let _ = sqlx::query(
                "INSERT INTO email_campaign_branch_log
                     (tenant_id, campaign_id, enrolment_id, contact_id, decision_step, condition,
                      next_step_order, reason, evidence)
                 VALUES ($1, $2, $3, $4, $5, 'replied', NULL, $6, $7)
                 ON CONFLICT (enrolment_id, decision_step) DO NOTHING",
            )
            .bind(tenant_id)
            .bind(campaign_id)
            .bind(enrolment_id)
            .bind(contact_id)
            .bind(decision_step)
            .bind("A person replied, so the sequence stopped. Do not keep selling to somebody who answered.")
            .bind(json!({ "reply_from": addr }) as Value)
            .execute(db)
            .await;
            stopped += 1;
        }
    }

    if stopped > 0 {
        tracing::info!(
            tenant = %tenant_id,
            count = stopped,
            "reply received: live campaign sequences stopped"
        );
    }

    // A reply can also START a campaign ("when they reply, send the onboarding sequence").
    let _started = enrol_for_engagement(db, tenant_id, &addr, "replied", None).await?;
    Ok(stopped)
}

/// An open or a click arrived from the provider. Enrol the person into every campaign whose
/// engagement trigger names that behaviour (and, for a click, that link).
pub async fn on_engagement(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
    kind: &str,
    url: Option<&str>,
) -> Result<usize, sqlx::Error> {
    if kind != "opened" && kind != "clicked" {
        return Ok(0);
    }
    enrol_for_engagement(db, tenant_id, address, kind, url).await
}

async fn enrol_for_engagement(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
    kind: &str,
    url: Option<&str>,
) -> Result<usize, sqlx::Error> {
    let addr = address.trim().to_lowercase();
    if !addr.contains('@') {
        return Ok(0);
    }

    let contact_ids = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM contacts
          WHERE tenant_id = $1 AND lower(trim(email)) = $2 AND coalesce(is_active, true) = true",
    )
    .bind(tenant_id)
    .bind(&addr)
    .fetch_all(db)
    .await?;
    if contact_ids.is_empty() {
        return Ok(0);
    }

    let campaigns = sqlx::query_scalar::<_, Uuid>(
        "SELECT t.campaign_id
           FROM email_campaign_engagement_triggers t
           JOIN email_campaigns c ON c.id = t.campaign_id
          WHERE t.tenant_id = $1
            AND t.is_active = true
            AND t.trigger_type = $2
            AND c.status = 'active'
            AND (
                 t.link_contains IS NULL
                 OR t.link_contains = ''
                 OR ($3 <> '' AND position(lower(t.link_contains) in lower($3)) > 0)
            )",
    )
    .bind(tenant_id)
    .bind(kind)
    .bind(url.unwrap_or(""))
    .fetch_all(db)
    .await?;

    let mut created = 0usize;
    for campaign_id in campaigns {
        for contact_id in &contact_ids {
            if enrol_into_campaign(db, tenant_id, *contact_id, campaign_id).await? {
                created += 1;
                tracing::info!(
                    campaign = %campaign_id,
                    contact = %contact_id,
                    trigger = %kind,
                    "engagement trigger: contact enrolled into a campaign"
                );
            }
        }
    }
    Ok(created)
}

/// The clock-driven arm: "did NOT open or click within N hours".
///
/// Runs on the worker's periodic pass. It reads the messages this account actually sent, keeps the
/// ones a person had `wait_hours` to react to and did not open or click, and enrols those contacts
/// into the campaign that names the rule. The unique enrolment index is the idempotency guard, so a
/// contact is enrolled once no matter how many silent messages they have.
pub async fn scan_silence_triggers(db: &PgPool) -> Result<usize, sqlx::Error> {
    let triggers = sqlx::query_as::<_, (Uuid, Uuid, i32)>(
        "SELECT tenant_id, campaign_id, coalesce(wait_hours, 24)
           FROM email_campaign_engagement_triggers
          WHERE is_active = true AND trigger_type = 'no_open_within'",
    )
    .fetch_all(db)
    .await?;

    let mut created = 0usize;
    for (tenant_id, campaign_id, wait_hours) in triggers {
        created += enrol_silent(db, tenant_id, campaign_id, wait_hours).await?;
    }
    Ok(created)
}

/// The same silence rule, for ONE campaign — what the screen's "Check now" runs, so an operator does
/// not have to wait for the ten-minute pass to see the rule work. Idempotent for the same reason.
pub async fn scan_silence_for_campaign(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
) -> Result<usize, sqlx::Error> {
    let waits = sqlx::query_scalar::<_, i32>(
        "SELECT coalesce(wait_hours, 24)
           FROM email_campaign_engagement_triggers
          WHERE tenant_id = $1 AND campaign_id = $2
            AND is_active = true AND trigger_type = 'no_open_within'",
    )
    .bind(tenant_id)
    .bind(campaign_id)
    .fetch_all(db)
    .await?;

    let mut created = 0usize;
    for wait_hours in waits {
        created += enrol_silent(db, tenant_id, campaign_id, wait_hours).await?;
    }
    Ok(created)
}

async fn enrol_silent(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
    wait_hours: i32,
) -> Result<usize, sqlx::Error> {
    let contacts = sqlx::query_scalar::<_, Uuid>(
        "SELECT DISTINCT m.contact_id
           FROM outbound_messages m
          WHERE m.tenant_id = $1
            AND m.channel = 'email'
            AND m.contact_id IS NOT NULL
            AND coalesce(m.sent_at, m.created_at) <= now() - ($2::int * interval '1 hour')
            AND coalesce(m.sent_at, m.created_at) > now() - interval '30 days'
            AND NOT EXISTS (
                  SELECT 1
                    FROM email_events ee
                    JOIN email_message_log ml
                      ON ml.tenant_id = ee.tenant_id
                     AND ml.provider_message_id = ee.provider_message_id
                   WHERE ml.outbound_message_id = m.id
                     AND ee.event IN ('opened', 'clicked')
                )
          LIMIT 50",
    )
    .bind(tenant_id)
    .bind(wait_hours)
    .fetch_all(db)
    .await?;

    let mut created = 0usize;
    for contact_id in contacts {
        if enrol_into_campaign(db, tenant_id, contact_id, campaign_id).await? {
            created += 1;
        }
    }
    Ok(created)
}

/// The branch rules and the per-rule counts, for the campaign screen.
pub async fn summary(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let branches = sqlx::query_as::<_, (i32, Option<i32>, String, Option<i32>, Option<String>)>(
        "SELECT b.step_order, s.branch_wait_hours, b.condition, b.next_step_order, b.label
           FROM email_campaign_step_branches b
           LEFT JOIN email_campaign_steps s
             ON s.campaign_id = b.campaign_id AND s.step_order = b.step_order
          WHERE b.campaign_id = $1
          ORDER BY b.step_order, b.condition",
    )
    .bind(campaign_id)
    .fetch_all(db)
    .await?;

    let mut rules: Vec<Value> = Vec::new();
    for (step_order, wait, condition, next, label) in branches {
        // Fold the per-condition rows into one rule per decision step, so the screen shows
        // "after step 1, wait 24h: opened -> 3, silence -> 4" rather than three loose rows.
        if let Some(rule) = rules
            .iter_mut()
            .find(|r| r.get("step_order").and_then(|v| v.as_i64()) == Some(step_order as i64))
        {
            if let Some(arr) = rule.get_mut("branches").and_then(|b| b.as_array_mut()) {
                arr.push(json!({
                    "condition": condition,
                    "next_step_order": next,
                    "label": label,
                }));
            }
        } else {
            rules.push(json!({
                "step_order": step_order,
                "wait_hours": wait,
                "branches": [{
                    "condition": condition,
                    "next_step_order": next,
                    "label": label,
                }],
            }));
        }
    }

    // `stopped` is what the console labels "stopped by a reply", so it must count REPLIES only. A
    // refusal-stopped enrolment (a step that can never be delivered — see runner::run_due) is a
    // different fact and gets its own count, or the screen would tell a customer that people replied
    // when in truth their mail could not go out.
    let counts = sqlx::query_as::<_, (i64, i64, i64, i64, i64)>(
        "SELECT
            count(*) FILTER (WHERE status = 'active'),
            count(*) FILTER (WHERE status = 'completed'),
            count(*) FILTER (WHERE status = 'stopped' AND coalesce(stop_reason, '') = 'replied'),
            count(*) FILTER (WHERE status = 'unsubscribed'),
            count(*) FILTER (WHERE status = 'stopped' AND coalesce(stop_reason, '') <> 'replied')
           FROM email_campaign_enrollments
          WHERE campaign_id = $1
            AND entity_type = 'contact'
            AND entity_id IN (SELECT id FROM contacts WHERE tenant_id = $2)",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .unwrap_or((0, 0, 0, 0, 0));

    let entered: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM email_campaign_branch_log
          WHERE campaign_id = $1 AND tenant_id = $2",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .unwrap_or(0);

    let by_condition = sqlx::query_as::<_, (String, i64)>(
        "SELECT condition, count(*)
           FROM email_campaign_branch_log
          WHERE campaign_id = $1 AND tenant_id = $2
          GROUP BY condition",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();

    let activity = sqlx::query_as::<_, (String, Option<String>, i32, String, Option<i32>, Option<String>, DateTime<Utc>)>(
        "SELECT coalesce(nullif(trim(coalesce(c.first_name, '') || ' ' || coalesce(c.last_name, '')), ''), coalesce(c.email, 'a contact')),
                c.email, l.decision_step, l.condition, l.next_step_order, l.reason, l.created_at
           FROM email_campaign_branch_log l
           LEFT JOIN contacts c ON c.id = l.contact_id AND c.tenant_id = l.tenant_id
          WHERE l.campaign_id = $1 AND l.tenant_id = $2
          ORDER BY l.created_at DESC
          LIMIT 60",
    )
    .bind(campaign_id)
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();

    Ok(json!({
        "campaign_id": campaign_id,
        "rules": rules,
        "counts": {
            "entered": entered,
            "active": counts.0,
            "completed": counts.1,
            "stopped": counts.2,
            "stopped_refused": counts.4,
            "unsubscribed": counts.3,
            "by_condition": by_condition.into_iter().collect::<std::collections::BTreeMap<String, i64>>(),
        },
        "activity": activity.into_iter().map(|(name, email, step, condition, next, reason, at)| json!({
            "contact_name": name,
            "contact_email": email,
            "decision_step": step,
            "condition": condition,
            "next_step_order": next,
            "reason": reason,
            "at": at,
        })).collect::<Vec<_>>(),
    }))
}

/// Window a decision waits for. Kept here so the runner and the screen read one rule.
pub fn wait_window(hours: i32) -> Duration {
    Duration::hours(hours.max(0) as i64)
}
