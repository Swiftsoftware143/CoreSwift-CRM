//! Tell the people who work a support queue that a customer wrote in (2026-11-30).
//!
//! WHY THIS EXISTS. Inbound mail became a ticket and nothing else happened. Measured on this
//! installation: two customer emails — one asking to move a booked consultation, one asking what a
//! flat rate buys — sat `new` in their workspace for ten days. A ticket is only visible to someone
//! who opens the Tickets screen, so a support inbox with no notice is a mailbox, not a desk.
//!
//! Every inbound-mail door in this app funnels through [`crate::helpdesk::ingest`], so the notice
//! lives HERE, beside the ticket it is about, and is written in the SAME transaction: either the
//! ticket and its notice commit together, or neither does. A failure to write the notice must not
//! lose the customer's mail, so callers log the error and carry on.
//!
//! One row per ACTIVE USER of the workspace, because the feed is read per-user
//! (`notifications.user_id = $2`). The recipient list is capped so a very large seat list cannot
//! flood the table from one email. This is an IN-APP notice only, so it sends no mail — but the
//! ticket ROW is not the only thing a synthetic sender leaves behind (2026-12-02). Measured live on
//! this installation: eight bell notices pointed at tickets that no longer existed, six of them from
//! probe mail ("PROBE t_… canary-here"). A probe's teardown deletes the ticket and its messages, not
//! the notice fan-out, and nothing ever removes it — so the operator's bell fills with dead links to
//! a test. A synthetic sender (`security::probe_addr::synthetic_requester`: reserved domains, the
//! fleet harness domains, `probe-`/`canary-`/`bounce+` locals, workspace-name fragments) therefore
//! writes NO notice: the ticket is still filed, so the queue keeps the record, but no seat is told.

use sqlx::PgConnection;
use uuid::Uuid;

/// The longest subject fragment a notice title carries. The feed renders one line.
const TITLE_SUBJECT_MAX: usize = 80;
/// The most seats one inbound email may notify. A workspace with more seats than this still gets
/// the ticket; only the notice fan-out is bounded.
const MAX_RECIPIENTS: i64 = 50;

/// What the customer did, from the workspace's point of view.
pub enum TicketNotice<'a> {
    /// The first message of a new conversation.
    Opened {
        number: i32,
        subject: &'a str,
        from: &'a str,
    },
    /// A further message on a conversation the workspace already has.
    Replied {
        number: i32,
        subject: &'a str,
        from: &'a str,
    },
}

/// Trim a subject for a one-line title, on a character boundary (never a byte index).
fn short(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return "(no subject)".to_string();
    }
    if t.chars().count() <= TITLE_SUBJECT_MAX {
        return t.to_string();
    }
    let mut out: String = t.chars().take(TITLE_SUBJECT_MAX - 1).collect();
    out.push('…');
    out
}

/// Write one unread notice per active user of `tenant_id` about activity on `ticket_id`.
///
/// Returns the number of notices written (0 when the workspace has no active seat), so a caller
/// or a test can tell "notified nobody" from "notified everybody".
pub async fn notify_ticket_activity(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    ticket_id: Uuid,
    notice: TicketNotice<'_>,
) -> Result<u64, sqlx::Error> {
    // A synthetic sender is a probe, a canary or a bounce report, never a customer. The ticket row
    // is still written by the caller (the queue keeps the record); only this fan-out is withheld, so
    // a test can never leave an unread bell entry that outlives the ticket it points at.
    let from_addr = match &notice {
        TicketNotice::Opened { from, .. } | TicketNotice::Replied { from, .. } => *from,
    };
    if let Some(reason) = crate::security::probe_addr::synthetic_requester(from_addr, "") {
        tracing::info!(from = %from_addr, reason, "support notice withheld: synthetic sender");
        return Ok(0);
    }

    let (title, message) = match notice {
        TicketNotice::Opened {
            number,
            subject,
            from,
        } => (
            format!("New support email #{}: {}", number, short(subject)),
            format!(
                "{from} wrote to your support inbox about ‘{}’. Open the ticket (#{number}) to read it and reply.",
                short(subject)
            ),
        ),
        TicketNotice::Replied {
            number,
            subject,
            from,
        } => (
            format!("Customer replied on ticket #{}: {}", number, short(subject)),
            format!(
                "{from} answered on the ‘{}’ ticket. Open it (#{number}) to read the new message and reply.",
                short(subject)
            ),
        ),
    };

    let result = sqlx::query(
        r#"INSERT INTO notifications
               (tenant_id, user_id, title, message, body, notification_type, read, metadata)
           SELECT $1, u.id, $2, $3, $3, 'support_ticket', false,
                  jsonb_build_object('ticket_id', $4::text, 'ticket_number', $5::text)
             FROM (SELECT id
                     FROM users
                    WHERE tenant_id = $1 AND COALESCE(is_active, true)
                    ORDER BY created_at
                    LIMIT $6) u"#,
    )
    .bind(tenant_id)
    .bind(&title)
    .bind(&message)
    .bind(ticket_id)
    .bind(match &notice {
        TicketNotice::Opened { number, .. } | TicketNotice::Replied { number, .. } => *number,
    })
    .bind(MAX_RECIPIENTS)
    .execute(conn)
    .await?;

    Ok(result.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn an_empty_subject_still_names_the_mail() {
        assert_eq!(short("   "), "(no subject)");
    }

    #[test]
    fn a_long_subject_is_cut_on_a_character_boundary() {
        let s = "é".repeat(200);
        let out = short(&s);
        assert_eq!(out.chars().count(), 80);
        assert!(out.ends_with('…'));
    }

    #[test]
    fn a_short_subject_is_kept_whole() {
        assert_eq!(
            short(" Can I move my consultation? "),
            "Can I move my consultation?"
        );
    }
}
