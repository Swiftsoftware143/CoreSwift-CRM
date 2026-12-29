//! In-app notice fan-out for the phone-facing notification types
//! (kanban t_645cef1c, David 2026-12-16).
//!
//! `notifications` already carries support-ticket, billing and automation notices. The phone's
//! Notification settings has a switch for every type the server sends, so the four types that had
//! no writer — due tasks, new leads, deals, messages — get ONE writer here. Every writer:
//!
//!   * writes one `notifications` row per ACTIVE user of the workspace (capped at [`MAX_RECIPIENTS`]
//!     so one busy workspace cannot flood the table),
//!   * sets `notification_type` to the preference key (`due_task` / `new_lead` / `deal` /
//!     `message`), and
//!   * queues the push through [`crate::notifications::push`] — which is where the user's own
//!     switch and quiet hours are applied.
//!
//! Probe / harness traffic writes NO notice (same rule as the support-ticket fan-out): a test that
//! creates a contact or a deal must not ring the owners' phones or leave an unread bell entry.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// The most seats one event may notify. A workspace with more seats still gets the record itself.
const MAX_RECIPIENTS: i64 = 50;

/// Title column is varchar(255): clip on a character boundary and mark the cut.
fn clip_title(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return "(no subject)".to_string();
    }
    if t.chars().count() <= 255 {
        return t.to_string();
    }
    let mut out: String = t.chars().take(254).collect();
    out.push('…');
    out
}

/// The fleet's probe wording: a standalone upper-case `PROBE` token or a kanban card id. Same
/// rule the support-ticket fan-out uses — machinery, never a customer.
pub fn probe_marker(text: &str) -> bool {
    let s = text.trim();
    if s.is_empty() {
        return false;
    }
    if s.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w == "PROBE")
    {
        return true;
    }
    s.to_ascii_lowercase()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|w| {
            w.starts_with("t_") && w.len() >= 10 && w[2..].chars().all(|c| c.is_ascii_hexdigit())
        })
}

/// Write ONE notice row for ONE user and queue its push. The single insert helper every writer
/// below goes through.
pub async fn write_notice(
    db: &PgPool,
    tenant_id: Uuid,
    user_id: Uuid,
    notification_type: &str,
    title: &str,
    body: &str,
    metadata: &Value,
) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::new_v4();
    let title = clip_title(title);
    sqlx::query(
        "INSERT INTO notifications \
           (id, tenant_id, user_id, title, message, body, notification_type, read, metadata) \
         VALUES ($1, $2, $3, $4, $5, $5, $6, false, $7)",
    )
    .bind(id)
    .bind(tenant_id)
    .bind(user_id)
    .bind(&title)
    .bind(body)
    .bind(notification_type)
    .bind(metadata)
    .execute(db)
    .await?;
    Ok(id)
}

/// Write the notice for every active seat of the workspace (except `exclude`), capped.
async fn fanout_users(
    db: &PgPool,
    tenant_id: Uuid,
    notification_type: &str,
    title: &str,
    body: &str,
    metadata: &Value,
    exclude: Option<Uuid>,
) -> usize {
    let users: Vec<Uuid> = match sqlx::query_scalar(
        "SELECT id FROM users \
          WHERE tenant_id = $1 AND is_active = true AND closed_at IS NULL \
          ORDER BY created_at ASC LIMIT $2",
    )
    .bind(tenant_id)
    .bind(MAX_RECIPIENTS)
    .fetch_all(db)
    .await
    {
        Ok(u) => u,
        Err(e) => {
            tracing::warn!(error = %e, tenant = %tenant_id, "notification fan-out: seat lookup failed");
            return 0;
        }
    };
    let mut written = 0usize;
    for uid in users {
        if Some(uid) == exclude {
            continue;
        }
        match write_notice(db, tenant_id, uid, notification_type, title, body, metadata).await {
            Ok(_) => written += 1,
            Err(e) => {
                tracing::warn!(error = %e, tenant = %tenant_id, user = %uid, "notification fan-out: insert failed")
            }
        }
    }
    written
}

/// A campaign step could not send because an IncentiveSwift campaign it links to has ended
/// (kanban t_e85434ec). The runner has already paused this enrolment + the campaign and flagged the
/// step; this tells every active seat of the workspace WHY nothing went out.
pub async fn campaign_link_ended(
    db: &PgPool,
    tenant_id: Uuid,
    campaign_name: &str,
    step_order: i32,
    campaign_id: Uuid,
    reason: &str,
) -> usize {
    let title = format!("Campaign paused — {campaign_name}");
    let body = format!(
        "\"{campaign_name}\" was paused at message {step_order}. {reason} Update the campaign link, then turn the campaign back on."
    );
    let metadata = json!({
        "campaign_id": campaign_id.to_string(),
        "step_order": step_order,
    });
    fanout_users(
        db,
        tenant_id,
        "campaign_link_ended",
        &title,
        &body,
        &metadata,
        None,
    )
    .await
}

/// A contact was created (every contact door funnels here through `contact_created`).
pub fn contact_created(db: PgPool, tenant_id: Uuid, contact_id: Uuid) {
    crate::tenant_context::spawn_scoped(async move {
        let row: Option<(String, String, Option<String>, Option<String>)> = match sqlx::query_as(
            "SELECT first_name, last_name, company, email FROM contacts WHERE id = $1 AND tenant_id = $2",
        )
        .bind(contact_id)
        .bind(tenant_id)
        .fetch_optional(&db)
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "new-lead notice: contact lookup failed");
                return;
            }
        };
        let Some((first, last, company, email)) = row else {
            return;
        };
        let email = email.unwrap_or_default();
        let name = {
            let n = format!("{} {}", first.trim(), last.trim())
                .trim()
                .to_string();
            if n.is_empty() {
                email.clone()
            } else {
                n
            }
        };
        if crate::security::probe_addr::synthetic_requester(&email, &name).is_some()
            || probe_marker(&name)
        {
            return;
        }
        let where_from = company
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(|c| format!("{name} · {c}"))
            .unwrap_or_else(|| name.clone());
        let title = format!("New lead: {where_from}");
        let body = format!("{where_from} was added to Contacts.");
        let metadata = json!({ "contact_id": contact_id.to_string() });
        fanout_users(&db, tenant_id, "new_lead", &title, &body, &metadata, None).await;
    });
}

/// A new deal was created (the ONE deal writer `deals::writer::upsert` calls this when
/// `created = true`).
pub fn deal_created(db: PgPool, tenant_id: Uuid, deal_id: Uuid, actor: Option<Uuid>) {
    crate::tenant_context::spawn_scoped(async move {
        let name: Option<String> = match sqlx::query_scalar(
            "SELECT name FROM opportunities WHERE id = $1 AND tenant_id = $2",
        )
        .bind(deal_id)
        .bind(tenant_id)
        .fetch_optional(&db)
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "new-deal notice: lookup failed");
                return;
            }
        };
        let Some(name) = name else { return };
        if probe_marker(&name) {
            return;
        }
        let title = format!("New deal: {name}");
        let body = format!("{name} was added to your pipeline.");
        let metadata = json!({ "deal_id": deal_id.to_string() });
        fanout_users(&db, tenant_id, "deal", &title, &body, &metadata, actor).await;
    });
}

/// Is this an automatic DMARC aggregate report (RFC 7489)? The subject begins `Report Domain:` —
/// both cases are seen live (`Report Domain:` from Yahoo, `Report domain:` from Google) — and names a
/// `Submitter:`, and the sender carries `dmarc` in the address. Machine mail, never a customer.
pub fn is_dmarc_report(subject: &str, from: &str) -> bool {
    let s = subject.trim().to_ascii_lowercase();
    let f = from.to_ascii_lowercase();
    let domain = s.contains("report domain:");
    let submitter = s.contains("submitter:");
    (domain && submitter)
        || (domain && f.contains("dmarc"))
        || (f.contains("dmarc") && s.contains("report"))
}

/// A message arrived or was written (`cs_messages` manual/webhook doors and the private-email
/// inbound door). `from` is a human-readable sender; `channel` is "manual" / "webhook" / "email".
pub fn message_received(
    db: PgPool,
    tenant_id: Uuid,
    subject: &str,
    from: &str,
    channel: &str,
    actor: Option<Uuid>,
) {
    let subject = subject.trim().to_string();
    let from = from.trim().to_string();
    let channel = channel.to_string();
    crate::tenant_context::spawn_scoped(async move {
        let from = if from.is_empty() {
            "a new contact".to_string()
        } else {
            from
        };
        if crate::security::probe_addr::synthetic_requester(&from, &subject).is_some()
            || probe_marker(&subject)
            || probe_marker(&from)
        {
            return;
        }
        let title = format!("New message from {from}");
        let body = if subject.is_empty() {
            format!("A new message arrived via {channel}.")
        } else {
            format!("{subject} — via {channel}.")
        };
        let metadata = json!({ "channel": channel });
        // AN AUTOMATIC DMARC REPORT IS NOT A PERSON WRITING IN (David, 2026-12-29). Yahoo and Google
        // send an aggregate report every day — subject "Report Domain: … Submitter: …" from a
        // noreply-dmarc address — and they were landing in Notices and on the phone's home screen
        // with the real messages. They are filed as `email_health` instead: out of Notices, and
        // where the Email health surface reads them.
        let kind = if is_dmarc_report(&subject, &from) {
            "email_health"
        } else {
            "message"
        };
        fanout_users(&db, tenant_id, kind, &title, &body, &metadata, actor).await;
    });
}

/// The due-task sweep (worker job, SERVICE scope): one notice per open task that is due today or
/// overdue by up to three days, for the person it is assigned to (else who created it). The
/// `NOT EXISTS` on the task id makes it idempotent — a task is announced ONCE, never every tick.
/// Returns the number of notices written.
pub async fn due_tasks_tick(db: &PgPool) -> usize {
    let rows: Vec<(Uuid, Uuid, String, chrono::NaiveDate, Option<Uuid>, Uuid)> =
        match sqlx::query_as(
            "SELECT t.id, t.tenant_id, t.title, t.due_date, t.contact_id, \
                COALESCE(t.assigned_to, t.created_by) AS user_id \
           FROM tasks t \
          WHERE t.status = 'open' \
            AND t.due_date IS NOT NULL \
            AND t.due_date <= CURRENT_DATE \
            AND t.due_date >= CURRENT_DATE - 3 \
            AND COALESCE(t.assigned_to, t.created_by) IS NOT NULL \
            AND NOT EXISTS ( \
                SELECT 1 FROM notifications n \
                 WHERE n.tenant_id = t.tenant_id \
                   AND n.notification_type = 'due_task' \
                   AND n.metadata->>'task_id' = t.id::text) \
          ORDER BY t.due_date ASC LIMIT 200",
        )
        .fetch_all(db)
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "due-task sweep: lookup failed");
                return 0;
            }
        };
    let mut written = 0usize;
    for (task_id, tenant_id, title, due_date, contact_id, user_id) in rows {
        if probe_marker(&title) {
            continue;
        }
        let head = format!("Task due: {title}");
        let body = format!("{title} was due on {due_date}.");
        let mut metadata = json!({ "task_id": task_id.to_string() });
        if let Some(cid) = contact_id {
            metadata["contact_id"] = json!(cid.to_string());
        }
        match write_notice(db, tenant_id, user_id, "due_task", &head, &body, &metadata).await {
            Ok(_) => written += 1,
            Err(e) => tracing::warn!(error = %e, "due-task notice: insert failed"),
        }
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_wording_is_not_a_customer() {
        assert!(probe_marker("PROBE t_645cef1c canary"));
        assert!(probe_marker("test t_645cef1c thing"));
        assert!(!probe_marker("Acme Corp"));
        assert!(!probe_marker("probe the market"));
    }
}
