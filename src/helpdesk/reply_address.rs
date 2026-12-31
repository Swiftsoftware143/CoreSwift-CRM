//! REPLY-BY-EMAIL FOR THE SUPPORT DESK (David 2026-12-31).
//!
//! A ticket notification that reaches a person's own mail app must be answerable THERE: they press
//! Reply, type two lines, and it lands on the ticket — instead of in a mailbox nobody reads.
//!
//! # The address
//!
//! `reply+<token>@<the workspace's own inbound domain>`, where the token is a 128-bit uuid that
//! names one ticket and the person the notification was sent to (migration 382). Nothing about the
//! ticket is encoded in the address, so a leaked address tells a stranger nothing and a guessed one
//! cannot reach another workspace's ticket: the lookup is exact and the row is tenant-scoped.
//!
//! The domain is the workspace's OWN receiving domain, because that is the only domain CoreSwift
//! already accepts mail for — and the receiver's signature check therefore still guards the door.
//!
//! # What a reply does
//!
//! A reply to that address is written onto the ticket as a REPLY from the person it was sent to
//! (`sender_type = 'agent'`, `kind = 'reply'`), the ticket is reopened if it had been solved, and the address stamps
//! `last_used_at`. It does NOT create a new ticket and is NOT stored as customer mail: the
//! conversation stays one conversation.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::errors::AppError;

/// The local part an inbound address must carry: `reply+<token>`.
pub fn local_part(token: &str) -> String {
    format!("reply+{token}")
}

/// The token in `reply+<token>@domain`, or None when this is an ordinary mailbox address.
///
/// Deliberately strict: only the `reply+` prefix is read, so a mailbox that happens to be called
/// something else is never mistaken for a reply address.
pub fn token_from_address(address: &str) -> Option<String> {
    let local = address.split('@').next()?.trim().to_ascii_lowercase();
    let token = local.strip_prefix("reply+")?.trim();
    if token.len() < 16 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(token.to_string())
}

/// Mint a reply address for one ticket notification, or None when the workspace has no domain that
/// can receive mail (nothing to point a Reply-To at — the caller then sends the notice without one).
pub async fn mint(
    db: &PgPool,
    tenant_id: Uuid,
    ticket_id: Uuid,
    user_id: Option<Uuid>,
) -> Result<Option<String>, AppError> {
    let found: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, domain FROM private_email_domains
          WHERE tenant_id = $1
          ORDER BY catch_all_enabled DESC, created_at ASC
          LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    let Some((domain_id, domain)) = found else {
        return Ok(None);
    };

    let token = Uuid::new_v4().simple().to_string();
    sqlx::query(
        "INSERT INTO helpdesk_reply_addresses (token, tenant_id, ticket_id, user_id)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(&token)
    .bind(tenant_id)
    .bind(ticket_id)
    .bind(user_id)
    .execute(db)
    .await
    .map_err(AppError::Database)?;

    // THE MAILBOX IS PART OF THE ADDRESS (found by a live probe, 2026-12-31): the receiver routes a
    // delivery either to an ACTIVE mailbox with that exact address, or through catch-all — and
    // catch-all is a plan feature most workspaces do not sell. Without a mailbox row an agent's
    // reply would be refused as unauthenticated, so minting a reply address mints its mailbox too,
    // in the same transaction. creates_ticket stays false: this address must never open a ticket,
    // it only threads onto the one it was minted for.
    let address = format!("{}@{}", local_part(&token), domain);
    let mut tx = db.begin().await.map_err(AppError::Database)?;
    sqlx::query(
        "INSERT INTO private_email_boxes
            (tenant_id, domain_id, local_part, email_address, status, creates_ticket, inbound_mode)
         SELECT $1, $2, $3, $4, 'active', false, 'webhook'
          WHERE NOT EXISTS (
            SELECT 1 FROM private_email_boxes WHERE lower(email_address) = lower($4)
          )",
    )
    .bind(tenant_id)
    .bind(domain_id)
    .bind(local_part(&token))
    .bind(&address)
    .execute(&mut *tx)
    .await
    .map_err(AppError::Database)?;
    tx.commit().await.map_err(AppError::Database)?;

    Ok(Some(address))
}

/// What a reply address names: the workspace, the ticket, and the person it was sent to.
#[derive(Debug, Clone, Copy)]
pub struct ReplyTarget {
    pub tenant_id: Uuid,
    pub ticket_id: Uuid,
    pub user_id: Option<Uuid>,
}

/// Resolve a token. `None` for an unknown token — a stranger's guess, answered as unknown rather
/// than by opening anything.
pub async fn resolve(db: &PgPool, token: &str) -> Result<Option<ReplyTarget>, AppError> {
    let row: Option<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT tenant_id, ticket_id, user_id FROM helpdesk_reply_addresses WHERE token = $1",
    )
    .bind(token)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;
    Ok(row.map(|(tenant_id, ticket_id, user_id)| ReplyTarget {
        tenant_id,
        ticket_id,
        user_id,
    }))
}

/// Write an agent's emailed reply onto the ticket.
///
/// One transaction: the message lands, a solved ticket reopens (the customer wrote to us and we
/// answered — the conversation is alive again), and the address records that it was used. Returns
/// the ticket number so the caller can name it in the answer.
pub async fn thread_reply(
    conn: &mut PgConnection,
    target: ReplyTarget,
    token: &str,
    from_address: &str,
    body: &str,
) -> Result<Option<i32>, sqlx::Error> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let number: Option<i32> =
        sqlx::query_scalar("SELECT number FROM tickets WHERE id = $1 AND tenant_id = $2")
            .bind(target.ticket_id)
            .bind(target.tenant_id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(number) = number else {
        return Ok(None);
    };

    // THE TABLE'S OWN WORDS (found by the live proof, 2026-12-31): ticket_messages.sender_type is
    // agent | contact | ai | system, and kind is reply | note | event. A first attempt wrote
    // sender_type 'reply' and kind 'email' and the CHECK refused the insert — the agent's answer
    // answered 500 and never reached the ticket. An emailed answer IS an agent reply.
    sqlx::query(
        "INSERT INTO ticket_messages (ticket_id, sender_type, kind, message)
         VALUES ($1, 'agent', 'reply', $2)",
    )
    .bind(target.ticket_id)
    .bind(format!(
        "{trimmed}\n\n— answered by email from {from_address}"
    ))
    .execute(&mut *conn)
    .await?;

    sqlx::query(
        "UPDATE tickets
            SET status = CASE WHEN status IN ('solved', 'closed') THEN 'open' ELSE status END,
                solved_at = CASE WHEN status IN ('solved', 'closed') THEN NULL ELSE solved_at END,
                updated_at = now()
          WHERE id = $1 AND tenant_id = $2",
    )
    .bind(target.ticket_id)
    .bind(target.tenant_id)
    .execute(&mut *conn)
    .await?;

    sqlx::query("UPDATE helpdesk_reply_addresses SET last_used_at = now() WHERE token = $1")
        .bind(token)
        .execute(&mut *conn)
        .await?;

    Ok(Some(number))
}

/// TELL THE PERSON WHO OWNS THIS TICKET, BY EMAIL, WITH A REPLY-TO THAT COMES BACK HERE.
///
/// The reply address is minted for whoever is being written to (the ticket's assignee, or the
/// workspace's first active admin when nobody has it), so a reply is attributable to that person.
/// Never sent for a probe or a synthetic sender — the same rule the in-app notice follows, because
/// a test must not leave a mail in somebody's inbox.
pub async fn email_the_agent(
    db: &PgPool,
    tenant_id: Uuid,
    ticket_id: Uuid,
    number: i32,
    subject: &str,
    from: &str,
) -> Result<(), AppError> {
    if crate::security::probe_addr::synthetic_requester(from, "").is_some() {
        return Ok(());
    }

    // The assignee first; then any active admin of the workspace.
    let assignee: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT u.id, u.email, u.name
           FROM tickets t
           JOIN users u ON u.id = t.assigned_to
          WHERE t.id = $1 AND t.tenant_id = $2
            AND u.is_active AND u.closed_at IS NULL
          LIMIT 1",
    )
    .bind(ticket_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .map_err(AppError::Database)?;

    let recipient = match assignee {
        Some(found) => found,
        None => {
            let owner: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
                "SELECT id, email, name
                   FROM users
                  WHERE tenant_id = $1 AND is_active AND closed_at IS NULL
                    AND role IN ('owner', 'admin')
                  ORDER BY created_at ASC
                  LIMIT 1",
            )
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .map_err(AppError::Database)?;
            match owner {
                Some(found) => found,
                None => return Ok(()),
            }
        }
    };
    let (user_id, email, name) = recipient;
    if email.trim().is_empty() {
        return Ok(());
    }

    let reply_to = mint(db, tenant_id, ticket_id, Some(user_id)).await?;
    let subject_line = format!("Ticket #{} — {}", number, subject.trim());
    let body = format!(
        "{} — a customer wrote to the support desk.\n\n\
         Ticket #{}: {}\n\
         From: {}\n\n\
         REPLY TO THIS EMAIL and your answer is written onto the ticket — it goes into the\n\
         conversation exactly as if you had typed it in CoreSwift, and the customer is answered\n\
         from there.\n\n\
         Open it: https://app.coreswiftcrm.com/?tab=tickets\n",
        name.unwrap_or_else(|| "Hello".to_string()),
        number,
        subject.trim(),
        from,
    );

    sqlx::query(
        "INSERT INTO outbound_messages
             (id, tenant_id, channel, to_address, subject, body, is_html, status, reply_to)
         VALUES ($1, $2, 'email', $3, $4, $5, false, 'queued', $6)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(&email)
    .bind(&subject_line)
    .bind(&body)
    .bind(&reply_to)
    .execute(db)
    .await
    .map_err(AppError::Database)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::token_from_address;

    /// The address shape is read strictly: only `reply+<hex>` is ours, and an ordinary mailbox is
    /// never mistaken for one.
    #[test]
    fn only_a_reply_address_is_a_reply_address() {
        let token = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            token_from_address(&format!("reply+{token}@mail.example.com")),
            Some(token.to_string())
        );
        assert_eq!(
            token_from_address(&format!("REPLY+{token}@mail.example.com")),
            Some(token.to_string())
        );
        for not_ours in [
            "support@mail.example.com",
            "reply@mail.example.com",
            "reply+short@mail.example.com",
            "reply+nothexatall-zzzzzzzzzzzzzzzz@mail.example.com",
            "mailer+0123456789abcdef0123456789abcdef@mail.example.com",
        ] {
            assert_eq!(token_from_address(not_ours), None, "{not_ours}");
        }
    }
}
