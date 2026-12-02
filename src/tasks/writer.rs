//! The ONE writer for `tasks`.
//!
//! Two doors reach it:
//!
//! * a person adding a task in the console (`POST /api/tasks` → [`insert`], `source = 'manual'`), and
//! * the scoring engine, when an event carries a contact ACROSS the workspace's hot-lead bar
//!   ([`generate_hot_lead_task`], `source = 'score_threshold'`).
//!
//! Both go through the same INSERT so the two can never disagree about what a task row looks like,
//! and the INSERT carries `ON CONFLICT … DO NOTHING` on the generation key, which is what makes a
//! replayed score event a no-op instead of a second task.

use super::models::{task_columns, NewTask, Task};
use super::settings;
use crate::errors::AppError;
use chrono::{Days, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// Insert one task.
///
/// `Ok(None)` means the row already existed (the generation key collided) — the caller did its job
/// and there is nothing new to report. `Ok(Some(task))` is a freshly written row.
pub async fn insert(db: &PgPool, tenant_id: Uuid, new: &NewTask) -> Result<Option<Task>, AppError> {
    let task = sqlx::query_as::<_, Task>(concat!(
        "INSERT INTO tasks (id, tenant_id, title, notes, due_date, priority, status, contact_id, \
             opportunity_id, assigned_to, created_by, source, source_key, trigger_score, \
             trigger_category, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, 'open', $7, $8, $9, $10, $11, $12, $13, $14, NOW(), NOW()) \
         ON CONFLICT (tenant_id, source_key) WHERE source_key IS NOT NULL DO NOTHING \
         RETURNING ",
        task_columns!()
    ))
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(&new.title)
    .bind(&new.notes)
    .bind(new.due_date)
    .bind(&new.priority)
    .bind(new.contact_id)
    .bind(new.opportunity_id)
    .bind(new.assigned_to)
    .bind(new.created_by)
    .bind(&new.source)
    .bind(&new.source_key)
    .bind(new.trigger_score)
    .bind(&new.trigger_category)
    .fetch_optional(db)
    .await?;
    Ok(task)
}

/// The crossing test, in ONE place: the score was below the bar and this event carried it to or
/// past it. Evaluated on every score change, so a replayed event that leaves the score already
/// above the bar is not a crossing (that is the idempotency the card asks for, before the unique
/// index even has to catch it).
pub fn crosses_bar(previous: i32, new: i32, threshold: i32) -> bool {
    previous < threshold && new >= threshold
}

/// A contact's score moved. Write the follow-up task IF this event carried it across the bar.
///
/// The crossing test is `previous < threshold && new >= threshold`, evaluated on EVERY score change,
/// not inside the engine's category-change block: a workspace may set its bar above 70, where a
/// later event moves the score over the bar while the category stays `hot` — the category-change
/// block would never run and the task would never appear.
///
/// Returns `Ok(Some(task))` when a task was written and `Ok(None)` on every other path (feature off,
/// no crossing, replayed crossing). Only a database failure is an `Err`, and the engine logs that
/// instead of failing the score write: a preference or a side effect must never cost the caller the
/// score update that already succeeded.
pub async fn generate_hot_lead_task(
    db: &PgPool,
    tenant_id: Uuid,
    contact_id: Uuid,
    previous_score: i32,
    new_score: i32,
) -> Result<Option<Task>, AppError> {
    let cfg = settings::read(db, tenant_id).await?;
    if !cfg.enabled {
        return Ok(None);
    }
    if !crosses_bar(previous_score, new_score, cfg.threshold) {
        return Ok(None);
    }

    // The contact must belong to THIS workspace. The FK on `tasks.contact_id` would happily accept
    // another tenant's contact id, which is exactly the shape a crafted request uses.
    let lead: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT CONCAT(first_name, ' ', last_name), email FROM contacts WHERE id = $1 AND tenant_id = $2",
    )
    .bind(contact_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    let Some((name, email)) = lead else {
        return Ok(None);
    };
    let name = name.trim().to_string();

    // The crossing NUMBER is part of the key: a replay inside this crossing collides (same number),
    // while a lead that goes hot again after the first task was worked gets a new one.
    let already: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM tasks \
          WHERE tenant_id = $1 AND contact_id = $2 AND source = 'score_threshold'",
    )
    .bind(tenant_id)
    .bind(contact_id)
    .fetch_one(db)
    .await?;

    let category = crate::scoring::models::score_category(new_score).to_string();
    let notes = format!(
        "Lead score crossed the workspace's hot-lead bar of {} and reached {new_score} \
         (was {previous_score}), which puts this contact in the '{category}' band.{}\n\n\
         Generated automatically by the scoring engine when the score crossed the bar.",
        cfg.threshold,
        match email.as_deref() {
            Some(e) => format!(" Reachable at {e}."),
            None => String::new(),
        }
    );

    let new = NewTask {
        title: format!("Follow up with {name} \u{2014} lead score {new_score}"),
        notes: Some(notes),
        due_date: Utc::now()
            .date_naive()
            .checked_add_days(Days::new(cfg.due_in_days.max(0) as u64)),
        // A lead that just went hot is the most urgent thing in the workspace's queue.
        priority: "high".to_string(),
        contact_id: Some(contact_id),
        opportunity_id: None,
        assigned_to: None,
        created_by: None,
        source: "score_threshold".to_string(),
        source_key: Some(format!("score_hot:{contact_id}:{}", already + 1)),
        trigger_score: Some(new_score),
        trigger_category: Some(category),
    };

    let created = insert(db, tenant_id, &new).await?;
    if let Some(task) = &created {
        tracing::info!(
            tenant = %tenant_id, contact = %contact_id, task = %task.id, score = new_score,
            "hot lead crossed the bar: follow-up task created"
        );
    }
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::crosses_bar;
    use crate::tasks::settings::DEFAULT_THRESHOLD;

    #[test]
    fn a_crossing_is_upward_only() {
        assert!(crosses_bar(50, DEFAULT_THRESHOLD, DEFAULT_THRESHOLD));
        assert!(crosses_bar(DEFAULT_THRESHOLD - 1, 95, DEFAULT_THRESHOLD));
        // landing exactly on the bar counts
        assert!(crosses_bar(69, 70, 70));
        // already above the bar: a later event is not a new crossing (this is the replay case)
        assert!(!crosses_bar(75, 85, 70));
        // a score that falls cannot cross upward
        assert!(!crosses_bar(80, 40, 70));
        // below the bar on both sides
        assert!(!crosses_bar(10, 20, 70));
        // a bar the workspace raised above 70 still fires on the later event that reaches it
        assert!(crosses_bar(72, 81, 80));
    }
}
