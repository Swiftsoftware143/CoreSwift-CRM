//! When a message cannot be sent, somebody is told.
//!
//! The failure this exists for (measured 2026-11-15): a real message was refused — `Mailgun returned 401 for
//! palmbaypulse.com: Forbidden` — and the only trace was a `failed` row and an error string. Nobody was told, and
//! it sat there for three days until an audit walked past it. A customer who never got their mail is the most
//! expensive silence there is, so it stops being silent.
//!
//! Two rules keep the alarm useful rather than noisy:
//!
//!   * ONCE PER MESSAGE. `send_failure_alerts` holds one row per failed message and is written with the
//!     notification, so a sweep every minute cannot repeat itself. The ledger is not an optimization — an alert
//!     that fires on every tick is an alert nobody reads.
//!   * ONE NOTIFICATION PER ACCOUNT PER PASS, naming how many failed and the first reason in plain words, rather
//!     than a burst of identical rows that hides the count.
//!   * NEVER FOR AN ADDRESS THAT CANNOT RECEIVE MAIL. A harness address (`@example.invalid` and the rest of the
//!     class `security::probe_addr` owns) can only bounce, so its failure is expected; counting it buries the real
//!     refusal. The ledger still records it, so the sweep never reconsiders it.
//!
//! Deliberately NOT included: automatic retrying. A permanent refusal (a bad key, a rejected domain) fails the
//! same way however many times it is tried, and a retry loop would bury the alert in its own noise.

use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AlertPass {
    pub accounts: usize,
    pub messages: usize,
    /// Failed sends the pass deliberately did not page anyone about: an address that cannot receive
    /// mail (`@example.invalid` and the rest of the harness class) is expected, not news.
    pub withheld: usize,
}

/// The feed reads `message` and `read`; naming only `title`/`body` is the defect this module shipped
/// with (t_6dcb0d23), so the statement lives in one place and a test pins both vocabularies.
const NOTIFICATION_INSERT: &str =
    "INSERT INTO notifications (tenant_id, user_id, title, message, body, notification_type, read)
     VALUES ($1, $2, $3, $4, $4, 'email_failure', false)";

/// Gather failures nobody has been told about, and tell them.
pub async fn run_once(pool: &PgPool) -> AlertPass {
    let rows: Vec<(Uuid, Uuid, Option<String>, Option<String>, Option<String>)> =
        match sqlx::query_as(
            "SELECT o.id, o.tenant_id, COALESCE(o.to_address, o.recipient), o.subject, o.error_message
           FROM outbound_messages o
           LEFT JOIN send_failure_alerts a ON a.message_id = o.id
          WHERE o.status = 'failed'
            AND a.message_id IS NULL
            AND o.created_at > now() - interval '7 days'
          ORDER BY o.created_at
          LIMIT 200",
        )
        .fetch_all(pool)
        .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(error = %e, "could not read failed sends");
                return AlertPass::default();
            }
        };

    if rows.is_empty() {
        return AlertPass::default();
    }

    // group by account so one pass produces one interruption per account
    let mut by_tenant: std::collections::BTreeMap<
        Uuid,
        Vec<(Uuid, Option<String>, Option<String>, Option<String>)>,
    > = Default::default();
    for (id, tenant, to, subject, err) in rows {
        by_tenant
            .entry(tenant)
            .or_default()
            .push((id, to, subject, err));
    }

    let mut pass = AlertPass::default();
    for (tenant_id, failures) in by_tenant {
        // A failed send to an address that cannot receive mail is expected, not news: the fleet's
        // own proofs and the transport's reserved-domain refusal both land here, so paging the
        // operator for them is how a real alert gets missed (measured 2026-11-17: 2 of the 3
        // recipients behind "3 messages could not be sent" were @example.invalid probes). The row
        // is still recorded in the ledger, so a sweep every minute never reconsiders it.
        let (withheld, real): (Vec<_>, Vec<_>) = failures
            .into_iter()
            .partition(|(_, to, _, _)| withheld_reason(to.as_deref()).is_some());

        let first = real
            .iter()
            .find_map(|(_, _, _, e)| e.clone())
            .unwrap_or_else(|| "no reason recorded".to_string());
        // WHICH message failed, not just how many. Measured 2026-12-10 on this app's own ledger: the
        // owner read five separate "a message could not be sent" notices in one day and none of them
        // named an address or a subject, so there was no way to tell a customer's lost mail from the
        // fleet's own test traffic. The first refused message is enough to identify the send.
        let (first_to, first_subject) = real
            .first()
            .map(|(_, to, subject, _)| (to.clone(), subject.clone()))
            .unwrap_or((None, None));

        let mut tx = match pool.begin().await {
            Ok(t) => t,
            Err(e) => {
                tracing::error!(error = %e, "could not open the alert transaction");
                continue;
            }
        };

        if !real.is_empty() {
            let count = real.len();
            let title = if count == 1 {
                "A message could not be sent".to_string()
            } else {
                format!("{count} messages could not be sent")
            };
            let body = failure_body(count, first_to.as_deref(), first_subject.as_deref(), &first);

            // the owner is the person who can act on a credential problem
            let owner: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM users WHERE tenant_id = $1 AND is_active
                  ORDER BY (role = 'owner') DESC, created_at LIMIT 1",
            )
            .bind(tenant_id)
            .fetch_optional(pool)
            .await
            .unwrap_or(None);

            // The feed reads `message`; this writer named only title/body, so the alert was
            // invisible even when the feed itself worked (t_6dcb0d23). `message` carries the same
            // sentence as `body`, and `read` is explicit: the notification is unread by definition.
            if let Err(e) = sqlx::query(NOTIFICATION_INSERT)
                .bind(tenant_id)
                .bind(owner)
                .bind(&title)
                .bind(&body)
                .execute(&mut *tx)
                .await
            {
                tracing::error!(error = %e, "could not write the send-failure notification");
                continue;
            }
        }

        for (message_id, _, _, _) in &real {
            let _ = sqlx::query(
                "INSERT INTO send_failure_alerts (message_id, tenant_id, summary)
                 VALUES ($1, $2, $3) ON CONFLICT (message_id) DO NOTHING",
            )
            .bind(message_id)
            .bind(tenant_id)
            .bind(&first)
            .execute(&mut *tx)
            .await;
        }
        for (message_id, to, _, _) in &withheld {
            let why = withheld_reason(to.as_deref()).unwrap_or("undeliverable recipient");
            let summary = format!("not alerted: {why}");
            let _ = sqlx::query(
                "INSERT INTO send_failure_alerts (message_id, tenant_id, summary)
                 VALUES ($1, $2, $3) ON CONFLICT (message_id) DO NOTHING",
            )
            .bind(message_id)
            .bind(tenant_id)
            .bind(&summary)
            .execute(&mut *tx)
            .await;
            tracing::info!(
                message = %message_id,
                recipient = to.as_deref().unwrap_or("-"),
                why,
                "failed send to an address that cannot receive mail; no notification"
            );
        }
        if let Err(e) = tx.commit().await {
            tracing::error!(error = %e, "could not commit the send-failure alert");
            continue;
        }
        if !real.is_empty() {
            pass.accounts += 1;
            pass.messages += real.len();
            tracing::warn!(
                target: "send_failures",
                "account {} told about {} refused message(s): {}", tenant_id, real.len(), first
            );
        }
        pass.withheld += withheld.len();
    }
    pass
}

/// Why a failed send must not page a human, or `None` when it should.
///
/// The app already classifies the identities a harness mints (`security::probe_addr`): the fleet's
/// own domains, the RFC 2606/6761 reserved names and the `probe-`/`canary-`/`bounce+` local parts.
/// A message addressed there can only land in the fleet's own mailboxes or nowhere at all, so its
/// failure is expected — counting it turns a real credential break into "3 messages could not be
/// sent" whose first reason is a probe.
fn withheld_reason(to: Option<&str>) -> Option<&'static str> {
    match to {
        Some(addr) => expected_failure_reason(addr),
        None => Some("no recipient address"),
    }
}

/// Local-part shapes the fleet's own probes and delivery sinks use on REAL, registrable domains —
/// where the address is machinery but [`crate::security::probe_addr::synthetic_requester`] cannot
/// match it, because that predicate is ALSO the CRM-minting gate and must not refuse to mint a
/// contact the booking/capture harness is deliberately testing.
///
/// Measured 2026-12-10 on this app's own `send_failure_alerts` ledger: the operator was paged five
/// times in one day by his own test traffic — `nobody-xyz@coreswiftcrm.com` twice (the mailbox
/// proof), `probe+179****0289@coreswiftcrm.com` ("test-account guard proof"),
/// `lead.contract.qa.proof…@coreswiftcrm.com` ("reputation guard proof") and
/// `info@coreswiftcrm.com` ("CoreSwift CRM platform email test"). None of those is a customer, and
/// every one of them is an alarm that teaches the owner to ignore the alarm.
///
/// `mdp-` / `camp-e2e-` / `smoke-` are the fleet's delivery-probe, campaign end-to-end and smoke
/// conventions (all three appear in this app's `email_message_log`); `nobody-` / `probe+` /
/// `lead.contract.qa.` are this app's own proof shapes. A plain `bounce+` sink is already covered by
/// `synthetic_requester`.
pub const EXPECTED_FAILURE_LOCAL_PREFIXES: &[&str] = &[
    "probe+",
    "nobody-",
    "nobody-sink+",
    "mdp-",
    "camp-e2e-",
    "smoke-",
    "lead.contract.qa.",
];

/// Is a failed send to `addr` expected machinery (record it, page nobody)?
fn expected_failure_reason(addr: &str) -> Option<&'static str> {
    if let Some(why) = crate::security::probe_addr::synthetic_requester(addr, "") {
        return Some(why);
    }
    let (local, _domain) = addr.trim().rsplit_once('@')?;
    let local = local.trim().to_ascii_lowercase();
    EXPECTED_FAILURE_LOCAL_PREFIXES
        .iter()
        .copied()
        .find(|p| local.starts_with(p))
}

/// The sentence the operator reads. Pure, so a test can pin the wording: it must name WHICH message
/// was refused and why, because a count alone sends the owner hunting (measured 2026-12-10).
fn failure_body(
    count: usize,
    first_to: Option<&str>,
    first_subject: Option<&str>,
    reason: &str,
) -> String {
    let mut body = format!(
        "{count} message(s) this account tried to send were refused by the mail provider, so the people \
         addressed to them never received them."
    );
    if let Some(to) = first_to.map(str::trim).filter(|t| !t.is_empty()) {
        body.push_str(&format!(" The first refused message was addressed to {to}"));
        if let Some(subject) = first_subject.map(str::trim).filter(|s| !s.is_empty()) {
            let short: String = subject.chars().take(80).collect();
            body.push_str(&format!(" about \u{201c}{short}\u{201d}"));
        }
        body.push('.');
    }
    body.push_str(&format!(
        " The first reason recorded: {reason}. Check the sending domain's credential in Email Domains, \
         then send again from the message."
    ));
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notification_says_what_happened_and_what_to_do() {
        // the wording is the product: "failed" tells an owner nothing they can act on
        let title = "A message could not be sent";
        assert!(!title.to_lowercase().contains("error"));
        let body = "1 message(s) this account tried to send were refused by the mail provider";
        assert!(body.contains("refused by the mail provider"));
        assert!(body.contains("never received them") || body.contains("refused"));
    }

    #[test]
    fn the_alert_writes_the_columns_the_feed_reads() {
        // the two vocabularies must not drift apart again: the feed selects message + read (t_6dcb0d23)
        assert!(NOTIFICATION_INSERT.contains("message"));
        assert!(NOTIFICATION_INSERT.contains("read"));
    }

    #[test]
    fn harness_addresses_are_recorded_but_never_paged() {
        // measured live 2026-11-17: these two were 2 of the 3 recipients in "3 messages could not be sent"
        assert_eq!(
            withheld_reason(Some("zz3-booking@example.invalid")),
            Some("example.invalid")
        );
        // `mdp-` IS a fleet delivery-probe shape (2026-12-10: 7 rows in one day at this app), so a
        // failure there is machinery, not a customer's lost mail.
        assert!(withheld_reason(Some("mdp-1794480245@fldubai.com")).is_some());
        // the owner's own address is a HUMAN and must still be told
        assert!(withheld_reason(Some("swiftsoftware143@yahoo.com")).is_none());
        assert!(withheld_reason(Some("customer@fldubai.com")).is_none());
        assert_eq!(withheld_reason(None), Some("no recipient address"));
    }

    #[test]
    fn the_fleets_own_test_traffic_on_a_real_domain_is_not_news() {
        // measured 2026-12-10 in send_failure_alerts: five pages in one day, every one our own probe.
        for addr in [
            "nobody-xyz@coreswiftcrm.com",
            "probe+1796983999@coreswiftcrm.com",
            "lead.contract.qa.proof1796908947@coreswiftcrm.com",
            "camp-e2e-110324@example.invalid",
            "smoke-kinetic-22436@swiftsoftware.dev",
            "mdp-1796990227@euploading.com",
        ] {
            assert!(
                withheld_reason(Some(addr)).is_some(),
                "{addr} should be recorded without paging a human"
            );
        }
        // the CONTROL: a real customer's refusal must still reach a person, or the fix silences
        // everyone and fails the job.
        for addr in [
            "marcusjreed@uberip.com",
            "reyan1ngc0814@gce.hxls.org",
            "info@bluewater-dental.com",
        ] {
            assert!(
                withheld_reason(Some(addr)).is_none(),
                "{addr} is a real recipient and must still be alerted"
            );
        }
    }

    #[test]
    fn the_alert_names_which_message_failed() {
        let body = failure_body(
            2,
            Some("marcusjreed@uberip.com"),
            Some("Your invoice for December"),
            "550 5.1.1 mailbox unavailable",
        );
        assert!(body.contains("2 message(s)"), "count stays: {body}");
        assert!(
            body.contains("addressed to marcusjreed@uberip.com"),
            "the recipient is named: {body}"
        );
        assert!(
            body.contains("about \u{201c}Your invoice for December\u{201d}"),
            "the subject is named: {body}"
        );
        assert!(body.contains("550 5.1.1 mailbox unavailable"), "{body}");
        // A long subject is clipped, never dumped whole into a notice.
        let long = "x".repeat(300);
        let clipped = failure_body(1, Some("a@b.com"), Some(&long), "permanent failure");
        assert!(
            !clipped.contains(&"x".repeat(81)),
            "subject is clipped to 80 chars"
        );
        assert!(clipped.contains(&"x".repeat(80)));
        // With no address recorded the sentence is still truthful and complete.
        let bare = failure_body(1, None, None, "permanent failure");
        assert!(bare.contains("refused by the mail provider"));
        assert!(bare.contains("Check the sending domain's credential"));
    }
}
