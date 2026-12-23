//! SENDER IDENTITY per campaign / per list (kanban t_198daf74; David's sender ruling 2026-12-22).
//!
//! Before this module the From identity was ONE per workspace. A campaign, a list and a broadcast
//! all mailed as `tenants.settings.communications.from_email` (else the earliest verified
//! `private_email_domains` row, else the platform) under one display name, and the automation lane
//! sent `noreply@mg.<main domain>`. David's ruling needs the OPPOSITE of one identity:
//!
//!   newsletters   From name "David Giraudy, Publisher, <Newsletter Name>"  from david@<domain>
//!   directory     "David Giraudy, Founder, ZaarHub"                        from david@zaarhub.com
//!   business      "David Giraudy, Founder / Account Manager, ZaarHub"      from david@zaarhub.com
//!
//! ONE rule, three shapes, the same as the signature chain (`signatures::resolve_chain`):
//!
//!   campaign / list override  ->  workspace identity today  ->  platform
//!
//! The writers (`campaigns`, `lists`, `broadcasts`) clean the choice through [`clean`], which refuses
//! anything that is not the workspace's own: a domain it has not verified, or an address that is not
//! one of its active mailboxes. The send path then reads the SNAPSHOT the writers stored on
//! `outbound_messages` (never the live campaign row) and the mailer composes [`from_header`].
//!
//! Nothing here invents a transport: an override only names a domain the workspace already sends
//! from, and `providers::load_delivery_config` / `load_automation_delivery_config` build the lane for
//! that domain with the credential already stored against it.

use sqlx::PgPool;
use uuid::Uuid;

use crate::errors::AppError;

/// The From identity chosen for one campaign / list / queued message.
///
/// `None` on either half means "the workspace identity", which is what every pre-existing row keeps:
/// the columns are NULL and the resolution falls through to exactly the code path it used before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SenderChoice {
    pub from_address: Option<String>,
    pub from_name: Option<String>,
}

impl SenderChoice {
    /// Nothing chosen — the workspace identity wins, byte-for-byte as before.
    pub fn is_empty(&self) -> bool {
        self.from_address.is_none() && self.from_name.is_none()
    }
}

/// The `From` header a mailer sends: `Name <addr>` when a display name is set, the address alone
/// otherwise.
///
/// One function, used by the Mailgun arm and by the unit tests, so the header the screen PREVIEWS and
/// the header the provider RECEIVES cannot be two different strings. A name carrying CR/LF or an
/// angle bracket would break (or forge) the header, so such a name is dropped and the address goes
/// alone rather than emitting something a header parser reads differently.
pub fn from_header(from_email: &str, from_name: Option<&str>) -> String {
    let address = from_email.trim();
    match from_name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name)
            if !address.contains('<')
                && !name.contains('\r')
                && !name.contains('\n')
                && !name.contains('<')
                && !name.contains('>') =>
        {
            format!("{name} <{address}>")
        }
        _ => address.to_string(),
    }
}

/// A display name as it may be stored: one line, no control characters, no angle brackets (they would
/// end the display name and start an address in the header), 120 characters at most.
pub fn clean_name(raw: &str) -> Result<String, AppError> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.contains('<') || cleaned.contains('>') {
        return Err(AppError::Validation(
            "A sender name cannot contain < or > — that is where the email address goes.".into(),
        ));
    }
    if cleaned.chars().count() > 120 {
        return Err(AppError::Validation(
            "A sender name can be at most 120 characters.".into(),
        ));
    }
    Ok(cleaned)
}

/// The domain half of an address, lower-cased, when the address is syntactically usable at all.
pub fn address_domain(raw: &str) -> Option<String> {
    let a = raw.trim();
    if a.is_empty() || a.len() > 254 || a.contains(char::is_whitespace) || a.contains('<') {
        return None;
    }
    let mut parts = a.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    if local.is_empty() || local.len() > 64 || local.starts_with('.') || local.ends_with('.') {
        return None;
    }
    if domain.len() < 3
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
        || !domain
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return None;
    }
    Some(domain.to_ascii_lowercase())
}

/// Does this workspace have `domain` verified as a sending domain? The check the writers AND the send
/// path both make: a From address on a domain the workspace has not verified is a refusal, never a
/// silent fallback to the workspace identity.
pub async fn domain_verified(db: &PgPool, tenant_id: Uuid, domain: &str) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM private_email_domains \
          WHERE tenant_id = $1 AND lower(domain) = lower($2) AND verified)",
    )
    .bind(tenant_id)
    .bind(domain)
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// Is this address one of the workspace's own active mailboxes?
pub async fn mailbox_active(db: &PgPool, tenant_id: Uuid, address: &str) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM private_email_boxes \
          WHERE tenant_id = $1 AND lower(email_address) = lower($2) AND status = 'active')",
    )
    .bind(tenant_id)
    .bind(address.trim())
    .fetch_one(db)
    .await
    .unwrap_or(false)
}

/// Clean AND validate one writer-supplied From address.
///
/// `Ok(None)` = nothing to store (empty clears it). `Err` = the sentence the caller sees: a malformed
/// address, or a domain this workspace has not verified and an address that is not one of its active
/// mailboxes. The domain is NAMED in the refusal, because "not allowed" without the name sends the
/// operator hunting through every domain row.
pub async fn clean_address(
    db: &PgPool,
    tenant_id: Uuid,
    raw: &str,
) -> Result<Option<String>, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let Some(domain) = address_domain(trimmed) else {
        return Err(AppError::Validation(format!(
            "'{trimmed}' is not an email address. Use a full address like name@yourdomain.com."
        )));
    };
    if domain_verified(db, tenant_id, &domain).await || mailbox_active(db, tenant_id, trimmed).await
    {
        return Ok(Some(trimmed.to_string()));
    }
    Err(AppError::Validation(format!(
        "The domain {domain} is not a verified sending domain on this workspace, and {trimmed} is not \
         one of its mailboxes. Verify {domain} in Inbox -> Email Domains & Sending first, or use an \
         address on a domain that is already verified."
    )))
}

/// Clean both halves of a writer-supplied choice. `address`/`name` are the RAW request values
/// (`Some("")` clears, `None` leaves alone — the caller decides tri-state by asking only for the
/// halves that were given).
pub async fn clean(
    db: &PgPool,
    tenant_id: Uuid,
    address: Option<&str>,
    name: Option<&str>,
) -> Result<SenderChoice, AppError> {
    let from_address = match address {
        Some(raw) => clean_address(db, tenant_id, raw).await?,
        None => None,
    };
    let from_name = match name {
        Some(raw) => {
            let cleaned = clean_name(raw)?;
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        }
        None => None,
    };
    Ok(SenderChoice {
        from_address,
        from_name,
    })
}

/// The From choice SNAPSHOTTED on one queued message (tenant-scoped, so another workspace's row is
/// simply not there). This is what the mailer reads: the snapshot was written when the message was
/// queued, so editing the campaign or the list afterwards cannot rewrite a message already in flight.
pub async fn snapshot(db: &PgPool, tenant_id: Uuid, msg_id: Uuid) -> SenderChoice {
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT from_address, from_name FROM outbound_messages WHERE id = $1 AND tenant_id = $2",
    )
    .bind(msg_id)
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .unwrap_or(None);
    let (from_address, from_name) = row.unwrap_or((None, None));
    SenderChoice {
        from_address: from_address
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        from_name: from_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_carries_the_name_and_the_address() {
        assert_eq!(
            from_header(
                "david@bocaluxeledger.com",
                Some("David Giraudy, Publisher, Boca Luxe Ledger")
            ),
            "David Giraudy, Publisher, Boca Luxe Ledger <david@bocaluxeledger.com>"
        );
    }

    #[test]
    fn no_name_is_the_bare_address() {
        assert_eq!(
            from_header("noreply@zaarhub.com", None),
            "noreply@zaarhub.com"
        );
        assert_eq!(
            from_header("noreply@zaarhub.com", Some("   ")),
            "noreply@zaarhub.com"
        );
    }

    #[test]
    fn a_header_injecting_name_is_dropped_not_emitted() {
        let out = from_header("david@zaarhub.com", Some("David\r\nBcc: x@y.com"));
        assert_eq!(out, "david@zaarhub.com");
        let out = from_header("david@zaarhub.com", Some("David <other@x.com>"));
        assert_eq!(out, "david@zaarhub.com");
    }

    #[test]
    fn a_name_is_one_line_without_control_characters() {
        assert_eq!(
            clean_name("  David   Giraudy, \n Publisher  ").unwrap(),
            "David Giraudy, Publisher"
        );
        assert!(clean_name("David <x@y.com>").is_err());
        assert!(clean_name(&"a".repeat(121)).is_err());
    }

    #[test]
    fn address_domains_are_read_conservatively() {
        assert_eq!(
            address_domain(" david@BocaLuxeLedger.com ").as_deref(),
            Some("bocaluxeledger.com")
        );
        assert!(address_domain("not-an-email").is_none());
        assert!(address_domain("david@").is_none());
        assert!(address_domain("@zaarhub.com").is_none());
        assert!(address_domain("david@localhost").is_none());
        assert!(address_domain("david@zaar..com").is_none());
        assert!(address_domain("da vid@zaarhub.com").is_none());
    }
}
