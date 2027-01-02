//! Email compliance — one gate in front of every class of outgoing mail.
//!
//! THE RULE (2026-11-19, David): platform mail, operator alerts, customer notifications and campaigns
//! are all mail this product sends on a customer's behalf, so all of them are held to the same
//! standard. There are three classes and the difference between them is what an opt-out is allowed
//! to stop:
//!
//! * `transactional` — receipts, password resets, security notices. Exempt from opt-out by law and
//!   must keep working for someone who unsubscribed from everything. NOT exempt from harm control: an
//!   address that hard-bounced or complained is never mailed again, in any class.
//! * `notification` — "your ticket was answered", digests, assignment alerts. Stoppable.
//! * `bulk` — campaigns and sequences. Stoppable, and carries the opt-out footer, the postal address
//!   and the one-click headers that Gmail/Yahoo require of bulk senders.
//!
//! The suppression list is PER ACCOUNT, never global: one customer's opt-out must not silence another
//! customer's mail to the same human.
//!
//! Rates are computed from `email_events` on read. Nothing stores a delivery rate — a stored rate is a
//! number that drifts from the events it claims to summarise.

pub mod webhook;

use axum::{
    extract::{Path, State},
    http::{header, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Extension, Json, Router,
};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::AppState;

pub const CLASS_BULK: &str = "bulk";
pub const CLASS_NOTIFICATION: &str = "notification";
pub const CLASS_TRANSACTIONAL: &str = "transactional";

/// Where the customer-facing pages live. Same host as the rest of the app's mailed links.
const APP_URL: &str = "https://app.coreswiftcrm.com";

/// Addresses are compared lowercased and trimmed: `David@X.com` and `david@x.com` are one human, and
/// a provider event carries whatever case the remote server said.
pub fn normalise(address: &str) -> String {
    address.trim().to_lowercase()
}

fn secret() -> Vec<u8> {
    std::env::var("JWT_SECRET")
        .unwrap_or_else(|_| "coreswift-email-compliance".to_string())
        .into_bytes()
}

fn sign(payload: &str) -> String {
    let mut mac =
        <Hmac<Sha256> as Mac>::new_from_slice(&secret()).expect("hmac accepts any key len");
    mac.update(payload.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// A tamper-proof opt-out token: tenant + address + class, signed. No expiry — an unsubscribe link in
/// a two-year-old message must still work, and there is no state to lose in a table.
pub fn token_for(tenant_id: Uuid, address: &str, mail_class: &str) -> String {
    let addr = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(normalise(address));
    let payload = format!("{tenant_id}.{addr}.{mail_class}");
    let sig = sign(&payload);
    format!("{payload}.{sig}")
}

pub fn verify_token(token: &str) -> Option<(Uuid, String, String)> {
    let mut parts = token.rsplitn(2, '.');
    let sig = parts.next()?;
    let payload = parts.next()?;
    if sign(payload) != sig {
        return None;
    }
    let mut it = payload.split('.');
    let tenant_id: Uuid = it.next()?.parse().ok()?;
    let address = String::from_utf8(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(it.next()?)
            .ok()?,
    )
    .ok()?;
    let mail_class = it.next()?.to_string();
    Some((tenant_id, address, mail_class))
}

pub fn unsubscribe_url(tenant_id: Uuid, address: &str, mail_class: &str) -> String {
    format!(
        "{APP_URL}/api/public/unsubscribe/{}",
        token_for(tenant_id, address, mail_class)
    )
}

/// The same opt-out link, hosted on the BUSINESS'S OWN portal host when it has one
/// (David, 2026-11-30, white-label): every link in a client's mail must belong to the tenant, so
/// "Stop these emails" cannot send a client to the platform's domain. The token is host-independent
/// (it signs tenant + address + class), so the app serves it identically on either host.
pub async fn unsubscribe_url_for(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
    mail_class: &str,
) -> String {
    let domain: Option<String> = sqlx::query_scalar(
        "SELECT domain FROM portal_hosts WHERE tenant_id = $1 AND is_active LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    match domain {
        Some(d) => format!(
            "https://portal.{d}/api/public/unsubscribe/{}",
            token_for(tenant_id, address, mail_class)
        ),
        None => unsubscribe_url(tenant_id, address, mail_class),
    }
}

/// Which stored suppression rows stop a message of this class.
fn blocking_classes(mail_class: &str) -> &'static [&'static str] {
    match mail_class {
        CLASS_TRANSACTIONAL => &["transactional"],
        CLASS_NOTIFICATION => &["all", "notification"],
        _ => &["all", "bulk"],
    }
}

/// Somebody asked this account to mail this address less. Returns the reason when that covers the
/// class we were about to send.
pub async fn suppression(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
    mail_class: &str,
) -> Option<String> {
    let classes: Vec<String> = blocking_classes(mail_class)
        .iter()
        .map(|c| c.to_string())
        .collect();
    sqlx::query_scalar::<_, String>(
        "SELECT reason FROM email_suppressions
          WHERE tenant_id = $1 AND address = $2 AND mail_class = ANY($3)
          ORDER BY created_at LIMIT 1",
    )
    .bind(tenant_id)
    .bind(normalise(address))
    .bind(&classes)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// Record a visitor's OWN marketing choice from a public form — the separate, unchecked box on the
/// item page and on a payment-link checkout (kanban t_c794675f, Card 14). Buying never signs anyone
/// up: the answer is whatever the box held. `granted: false` is a real answer too (they were asked
/// and left it unticked), so it is written as history in the same log rather than assumed.
pub async fn record_consent(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
    granted: bool,
    how: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO email_consent (tenant_id, address, mail_class, state, how)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(tenant_id)
    .bind(normalise(address))
    .bind(CLASS_BULK)
    .bind(if granted { "granted" } else { "revoked" })
    .bind(how)
    .execute(db)
    .await?;
    Ok(())
}

/// Record an opt-out / bad address. Idempotent: pressing the button twice is one suppression.
/// Returns nothing; the row id and created_at are read back so the consent mirror's idempotency
/// key names THIS opt-out row (a repeat replays; a lift + fresh opt-out is a new event).
pub async fn suppress(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
    reason: &str,
    mail_class: &str,
    source: &str,
) -> Result<(), sqlx::Error> {
    let (row_id, created_at): (Uuid, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
        "INSERT INTO email_suppressions (tenant_id, address, mail_class, reason, source)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, address, mail_class)
         DO UPDATE SET reason = EXCLUDED.reason, source = EXCLUDED.source, updated_at = now()
         RETURNING id, created_at",
    )
    .bind(tenant_id)
    .bind(normalise(address))
    .bind(mail_class)
    .bind(reason)
    .bind(source)
    .fetch_one(db)
    .await?;

    // Only a human's own choice is consent history; a bounce is not an opinion.
    if mail_class != CLASS_TRANSACTIONAL {
        let _ = sqlx::query(
            "INSERT INTO email_consent (tenant_id, address, mail_class, state, how)
             VALUES ($1, $2, $3, 'revoked', $4)",
        )
        .bind(tenant_id)
        .bind(normalise(address))
        .bind(if mail_class == "all" {
            CLASS_BULK
        } else {
            mail_class
        })
        .bind(source)
        .execute(db)
        .await;
    }

    // CONSENT-LAYER OPT-OUT FEED (kanban t_dd60a657): mirror this local suppression to the shared
    // service when the account has a credential. Best effort, in the background — the local row is
    // written and the local gate already honours it.
    crate::consent_layer::mirror_suppression(
        db, tenant_id, address, reason, mail_class, source, row_id, created_at,
    );

    Ok(())
}

/// One row per send attempt, written BEFORE the provider is asked, so a later provider event can be
/// attributed to this account and this class.
pub async fn log_attempt(
    db: &PgPool,
    tenant_id: Uuid,
    outbound_message_id: Option<Uuid>,
    mail_class: &str,
    address: &str,
    subject: Option<&str>,
    provider: Option<&str>,
    status: &str,
    detail: Option<&str>,
) {
    let _ = sqlx::query(
        "INSERT INTO email_message_log
            (tenant_id, outbound_message_id, mail_class, address, subject, provider, status, detail)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(tenant_id)
    .bind(outbound_message_id)
    .bind(if mail_class == "all" {
        CLASS_BULK
    } else {
        mail_class
    })
    .bind(normalise(address))
    .bind(subject)
    .bind(provider)
    .bind(status)
    .bind(detail)
    .execute(db)
    .await;
}

/// Stamp the provider's own message id onto the newest attempt for this address, so the event stream
/// can join back to the row. Best-effort: a missing id costs attribution, never the send.
pub async fn attach_provider_id(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
    provider_message_id: &str,
) {
    let _ = sqlx::query(
        "UPDATE email_message_log SET provider_message_id = $3
          WHERE id = (SELECT id FROM email_message_log
                       WHERE tenant_id = $1 AND address = $2 AND provider_message_id IS NULL
                       ORDER BY created_at DESC LIMIT 1)",
    )
    .bind(tenant_id)
    .bind(normalise(address))
    .bind(provider_message_id)
    .execute(db)
    .await;
}

pub async fn record_event(
    db: &PgPool,
    tenant_id: Uuid,
    provider: &str,
    provider_message_id: Option<&str>,
    address: Option<&str>,
    event: &str,
    severity: Option<&str>,
    reason: Option<&str>,
    occurred_at: chrono::DateTime<chrono::Utc>,
    raw: Option<Value>,
) {
    // Stored WITHOUT the angle brackets the provider wraps around a message id. The send log's own id
    // came back from Mailgun's send response WITH them, so the two columns would otherwise describe the
    // same message in two spellings and every report that joins them would silently find nothing.
    let normalised_id = provider_message_id.map(|id| {
        id.trim()
            .trim_start_matches('<')
            .trim_end_matches('>')
            .to_string()
    });
    let _ = sqlx::query(
        "INSERT INTO email_events
            (tenant_id, provider, provider_message_id, address, event, severity, reason, occurred_at, raw)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT DO NOTHING",
    )
    .bind(tenant_id)
    .bind(provider)
    .bind(normalised_id.clone())
    .bind(address.map(normalise))
    .bind(event)
    .bind(severity)
    .bind(reason)
    .bind(occurred_at)
    .bind(raw)
    .execute(db)
    .await;

    // AN OPEN IS A BEHAVIOURAL EVENT, NOT A DELIVERABILITY STATISTIC (David, 2026-12-04).
    //
    // The provider's "opened" already lands here, and until now it only ever fed the compliance
    // rates — so "a customer opened your email" was known to the database and reached no one. The
    // default cadence's follow-up step is a rule on this label; the contact is found by ADDRESS,
    // scoped to the tenant that received the webhook, and the dispatch is fire-and-forget so a
    // provider callback never waits on the rules engine.
    //
    // "clicked" is deliberately NOT fanned out here: a click is a stronger signal, but the card is
    // about opens, and a second label with no default step is a promise without a consumer. Add it
    // with its step, not before.
    if event == "opened" {
        if let Some(addr) = address.map(normalise) {
            let db: sqlx::PgPool = (*db).clone();
            crate::tenant_context::spawn_scoped(async move {
                let contact: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM contacts
                      WHERE tenant_id = $1 AND lower(email) = lower($2) AND is_active
                      ORDER BY created_at DESC LIMIT 1",
                )
                .bind(tenant_id)
                .bind(&addr)
                .fetch_optional(&db)
                .await
                .ok()
                .flatten();
                if let Some(contact_id) = contact {
                    crate::events::dispatcher::dispatch_rule_event(
                        &db,
                        tenant_id,
                        "email.opened",
                        Some("contact"),
                        Some(contact_id),
                    )
                    .await;
                }
            });
        }
    }
}

/// True when an address can only belong to the fleet's own machinery, so a message to it can never
/// be a customer's. This is the SAME predicate the mail layer consults before handing a message to
/// the provider ([`crate::security::probe_addr::harness_domain`] / `harness_mail_stem`).
///
/// Why the report needs it (measured 2026-12-04, operator account): 114 hard bounces to
/// `probe-…@example.invalid` — all of them pre-suppression harness traffic from 2026-11-22…26 —
/// sat inside the 30-day window and dragged the Mail compliance pane to “35.7% delivered”, which
/// reads exactly like a deliverability alarm on a domain whose customer mail was fine. Our own
/// checks must never be counted against the owner's sending reputation; they are reported
/// separately as `test_messages_excluded`.
fn is_test_recipient(addr: &str) -> bool {
    crate::security::probe_addr::harness_domain(addr).is_some()
        || crate::security::probe_addr::harness_mail_stem(addr).is_some()
}

/// True when the address is one of the fleet's own delivery sinks (`nobody-sink+…@<domain>`,
/// `<app>-sink@…`). Reporting-only: the SEND path must keep handing these to the provider, because
/// proof harnesses read what lands there. See
/// [`crate::security::probe_addr::sink_recipient`].
fn addr_is_sink(addr: &str) -> bool {
    crate::security::probe_addr::sink_recipient(addr).is_some()
}

/// Delivery evidence for one account, computed from the event ledger over a window.
///
/// Rates describe mail to REAL people. Fleet harness addresses
/// (`probe-…@example.invalid`, `…@local.coreswift`, `canary-…`) are excluded from every bucket and
/// from the `sent` denominator, and their message count is published as
/// `test_messages_excluded` so the exclusion is visible rather than silent. A test address can
/// only ever bounce, so counting it as a customer failure manufactures an alarm.
pub async fn rates(db: &PgPool, tenant_id: Uuid, days: i64) -> Value {
    let events = sqlx::query_as::<_, (Option<String>, String, i64)>(
        "SELECT address, event, count(*)
           FROM email_events
          WHERE tenant_id = $1 AND occurred_at > now() - ($2 || ' days')::interval
          GROUP BY 1, 2",
    )
    .bind(tenant_id)
    .bind(days.to_string())
    .fetch_all(db)
    .await
    .unwrap_or_default();

    let (mut delivered, mut bounced, mut complained, mut dropped, mut failed) =
        (0i64, 0i64, 0i64, 0i64, 0i64);
    for (address, event, n) in &events {
        if address.as_deref().is_some_and(is_test_recipient) {
            continue;
        }
        // A DELIVERY SINK IS OUR OWN PLUMBING (2026-12-05). See
        // [`crate::security::probe_addr::sink_recipient`]: `nobody-sink+…@<customer-domain>` can
        // never report a delivery, so an event on one is not evidence about customer mail.
        if address
            .as_deref()
            .is_some_and(|a| !a.is_empty() && addr_is_sink(a))
        {
            continue;
        }
        match event.as_str() {
            "delivered" => delivered += n,
            "bounced" => bounced += n,
            "complained" => complained += n,
            "dropped" => dropped += n,
            "failed" => failed += n,
            _ => {}
        }
    }

    // One message row per recipient per attempt: the honest denominator, minus the harness class.
    let sends = sqlx::query_as::<_, (Option<String>, String, i64)>(
        "SELECT address, status, count(*)
           FROM email_message_log
          WHERE tenant_id = $1 AND created_at > now() - ($2 || ' days')::interval
          GROUP BY 1, 2",
    )
    .bind(tenant_id)
    .bind(days.to_string())
    .fetch_all(db)
    .await
    .unwrap_or_default();

    let mut sent = 0i64;
    let mut test_excluded = 0i64;
    let mut sink_excluded = 0i64;
    for (address, status, n) in &sends {
        if address.as_deref().is_some_and(is_test_recipient) {
            test_excluded += n;
            continue;
        }
        if address
            .as_deref()
            .is_some_and(|a| !a.is_empty() && addr_is_sink(a))
        {
            sink_excluded += n;
            continue;
        }
        if status == "sent" {
            sent += n;
        }
    }

    let denom = if sent > 0 { sent as f64 } else { 1.0 };
    let pct = |n: i64| ((n as f64 / denom) * 1000.0).round() / 10.0;

    json!({
        "window_days": days,
        "sent": sent,
        "delivered": delivered,
        "bounced": bounced,
        "complained": complained,
        "dropped": dropped,
        "failed": failed,
        "delivery_rate": pct(delivered),
        "bounce_rate": pct(bounced),
        // Gmail/Yahoo bulk-sender rules: stay under 0.3% or the mailbox provider starts refusing.
        "complaint_rate": pct(complained),
        "complaint_rate_ceiling": 0.3,
        // Our own checks, kept out of the numbers above and reported so the exclusion is visible.
        "test_messages_excluded": test_excluded,
        // The fleet's own delivery sinks (`nobody-sink+…@<customer-domain>`) are not customer mail
        // either: a sink can never report a delivery, so counting it holds the rate down for no
        // reason. Reported, never silently dropped.
        "sink_messages_excluded": sink_excluded,
        "no_events_yet": delivered + bounced + complained + dropped + failed == 0,
    })
}

/// The gate's verdict for one message, computed once and applied by the transport.
pub struct Gate {
    /// `Some(reason)` = do not send: this account has been asked not to mail this address in this
    /// class, or the address is known bad.
    pub blocked: Option<String>,
    /// The block came from the address being UNREACHABLE rather than from a customer choice — an
    /// RFC-reserved name or a name on this deployment's own sending domain. A send that opens such a
    /// row was never attempted, so it is stored `suppressed` (not `failed`): blaming the provider for
    /// a bounce that could not happen pollutes the workspace's failure list and hides real ones
    /// (measured 2026-12-10: the pre-provider refusal was stored `failed` while its own sentence said
    /// "suppressed").
    pub undeliverable: bool,
    /// Provider-level opt-out headers (`h:List-Unsubscribe`, `h:List-Unsubscribe-Post`), empty for
    /// transactional mail, which is legally exempt and must not invite an opt-out it cannot honour.
    pub headers: Vec<(String, String)>,
    pub footer_html: String,
    pub footer_text: String,
    /// The account's settings blob, so the caller can read its own allowance without a second query.
    pub settings: Value,
}

/// Where the account's postal address lives in settings (CAN-SPAM requires one in bulk mail). Kept in
/// the jsonb settings the account already owns — no migration, and the console can set it.
fn postal_address(settings: &Value) -> Option<String> {
    settings
        .get("branding")
        .and_then(|b| b.get("postal_address"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            settings
                .get("postal_address")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

/// Build the gate for one message. Never fails: a database that cannot answer must not silently turn
/// an opt-out off, so a failed suppression read is treated as "send" only for transactional mail and
/// as "refuse" for the two stoppable classes — the safe side of the only decision that matters.
/// A recipient that CANNOT receive, decided BEFORE the provider is called.
///
/// Provider-side suppression is per-address and only learns after a 550 has already been paid for in
/// reputation. Two cases are knowable in advance and are exactly the ones a test account produces: a
/// placeholder/reserved domain, and a made-up local part on a domain THIS deployment hosts (no mailbox
/// there, so the only possible outcome is a bounce). Refusing them costs the sender nothing and keeps
/// the domain's reputation out of a hole it never chose.
async fn cannot_receive(db: &PgPool, addr: &str) -> Option<String> {
    let (_local, domain) = addr.rsplit_once('@')?;
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    let reserved = matches!(
        domain.as_str(),
        "example.com"
            | "example.net"
            | "example.org"
            | "example.dev"
            | "example.invalid"
            | "localhost"
    ) || domain.ends_with(".invalid")
        || domain.ends_with(".test")
        || domain.ends_with(".local")
        || domain.ends_with(".example");
    if reserved {
        return Some(format!(
            "{addr} is a placeholder address — nothing can receive it, so it would bounce"
        ));
    }

    // A test/QA local part. These are produced by proof harnesses and demo accounts, never by a real
    // customer, and every one of them is a bounce that costs the sending domain's reputation.
    const TEST_LOCAL: [&str; 9] = [
        "lead.contract.qa.",
        "zzprobe",
        "selftest",
        "self-test",
        "qa-probe",
        "probe.",
        "probe-",
        "test-probe",
        "noreply-test",
    ];
    let local_lc = addr.split('@').next().unwrap_or("").to_ascii_lowercase();
    // On OUR OWN sending domain the leading word alone is enough: no real customer of ours holds an
    // address at the domain we send from, so `probe+123@`, `test@`, `qa-...@` are accounts WE made and
    // mail to them can only bounce. `mail.example.com` is the sending subdomain of `example.com`; both
    // count as ours. A customer's own domain is never judged this way.
    let own_domain = std::env::var("EMAIL_FROM")
        .ok()
        .and_then(|f| {
            f.rsplit_once('@')
                .map(|(_, d)| d.trim().trim_end_matches('>').to_ascii_lowercase())
        })
        .unwrap_or_default();
    let own_apex = own_domain.trim_start_matches("mail.").to_string();
    const MADE_UP: [&str; 6] = ["probe", "test", "qa", "demo", "sample", "selftest"];
    if !own_domain.is_empty()
        && (domain == own_domain || domain == own_apex)
        && MADE_UP.iter().any(|p| local_lc.starts_with(p))
    {
        return Some(format!(
            "{addr} is a test account on our own domain — mail to it can only bounce"
        ));
    }

    if TEST_LOCAL.iter().any(|p| local_lc.starts_with(p)) {
        return Some(format!(
            "{addr} is a test address — proof harnesses must not send mail that bounces"
        ));
    }

    // OUR OWN SENDING DOMAIN, whether or not private email is configured for it. An address there with
    // no mailbox cannot receive and the only outcome is a 550 — measured 2026-12-10 on
    // info@coreswiftcrm.com, mailed by the console's own "send test email" button and by a mail-check
    // harness. The mailbox table is the truth; if it cannot be read we assume the mailbox exists, so a
    // database hiccup can never silence real mail.
    let own_domain = std::env::var("EMAIL_FROM")
        .ok()
        .and_then(|f| {
            f.rsplit_once('@')
                .map(|(_, d)| d.trim().trim_end_matches('>').to_ascii_lowercase())
        })
        .unwrap_or_default();
    if !own_domain.is_empty() {
        let own_apex = own_domain.trim_start_matches("mail.").to_string();
        if domain == own_domain || domain == own_apex {
            let exists = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM private_email_boxes b WHERE lower(b.email_address) = lower($1))",
            )
            .bind(addr)
            .fetch_one(db)
            .await
            .unwrap_or(true);
            if !exists {
                return Some(format!(
                    "no mailbox at {addr} — mail there bounces; create the mailbox or send elsewhere"
                ));
            }
        }
    }

    // A domain this deployment hosts: only a real mailbox (or a catch-all) can receive there.
    let row = sqlx::query_as::<_, (bool, bool)>(
        "SELECT d.catch_all_enabled,
                EXISTS (SELECT 1 FROM private_email_boxes b
                         WHERE b.domain_id = d.id AND lower(b.email_address) = lower($2))
           FROM private_email_domains d
          WHERE lower(d.domain) = $1
          ORDER BY d.created_at
          LIMIT 1",
    )
    .bind(&domain)
    .bind(addr)
    .fetch_optional(db)
    .await;
    match row {
        Ok(Some((catch_all, exists))) if !catch_all && !exists => Some(format!(
            "no mailbox at {addr} — sending there bounces; create the mailbox or use a real address"
        )),
        Ok(_) => None,
        Err(e) => {
            // An unreadable answer must not silently refuse real mail; log it and let the send proceed.
            tracing::warn!("recipient validity read failed for {domain}: {e}");
            None
        }
    }
}

pub async fn gate(db: &PgPool, tenant_id: Uuid, address: &str, mail_class: &str) -> Gate {
    let addr = normalise(address);
    let cannot_receive_reason = cannot_receive(db, &addr).await;
    let undeliverable = cannot_receive_reason.is_some();
    let mut blocked = cannot_receive_reason;
    let classes: Vec<String> = blocking_classes(mail_class)
        .iter()
        .map(|c| c.to_string())
        .collect();

    if blocked.is_none() {
        match sqlx::query_scalar::<_, String>(
            "SELECT reason FROM email_suppressions
          WHERE tenant_id = $1 AND address = $2 AND mail_class = ANY($3)
          ORDER BY created_at LIMIT 1",
        )
        .bind(tenant_id)
        .bind(&addr)
        .bind(&classes)
        .fetch_optional(db)
        .await
        {
            Ok(found) => blocked = found,
            Err(e) => {
                tracing::error!("suppression read failed for tenant {tenant_id}: {e}");
                if mail_class != CLASS_TRANSACTIONAL {
                    blocked = Some("suppression list unavailable".to_string());
                }
            }
        }
    }

    // CONSENT-LAYER SHADOW SEAM (kanban t_dd60a657). Inert unless this account has a credential
    // (CONSENT_LAYER_URL + CONSENT_LAYER_TOKEN + CONSENT_LAYER_TENANT_ID). This single hook covers
    // both checks — before queueing and before sending — because both call this gate. Shadow:
    // a suppression (must_block) stops the send; a missing record is logged and let through; an
    // unreachable service stops the send (fail closed). The local suppression list above still
    // runs first, so nothing here can loosen what the account already asked for.
    if blocked.is_none() {
        if let Some(reason) =
            crate::consent_layer::shadow_gate_reason(tenant_id, &addr, mail_class).await
        {
            blocked = Some(reason);
        }
    }

    // Account identity for the footer, and the postal address legal bulk mail must carry.
    let row = sqlx::query_as::<_, (Option<String>, Value)>(
        "SELECT name, coalesce(settings, '{}'::jsonb) FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let account = row
        .as_ref()
        .and_then(|(name, _)| name.clone())
        .unwrap_or_else(|| "CoreSwift CRM".to_string());
    let postal = row
        .as_ref()
        .and_then(|(_, settings)| postal_address(settings));

    // ONE FOOTER, EDITED IN ONE PLACE (David, 2026-11-23): "there should be somewhere in some settings
    // that makes it universal so if it's edited then it goes everywhere else". The link itself was
    // already universal — a single signed opt-out URL per (account, address, class) — but the WORDING
    // around it was hard-coded here, so an owner who wanted different words had to edit every email.
    // Both lines are settings now, read here, and this gate is on the path of every outgoing message.
    let footer_copy = row
        .as_ref()
        .and_then(|(_, settings)| settings.get("compliance"))
        .and_then(|c| c.get("footer"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let link_label = footer_copy
        .get("link_label")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("Stop these emails")
        .to_string();
    // An optional sentence above the link: why the person is receiving this. Empty means no line.
    let reason_line = footer_copy
        .get("reason_line")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);

    let mut headers = Vec::new();
    let mut footer_html = String::new();
    let mut footer_text = String::new();

    if mail_class != CLASS_TRANSACTIONAL {
        let url = unsubscribe_url_for(db, tenant_id, &addr, mail_class).await;
        headers.push(("h:List-Unsubscribe".to_string(), format!("<{url}>")));
        // RFC 8058: lets Gmail/Yahoo render their own unsubscribe button and post it with no human.
        headers.push((
            "h:List-Unsubscribe-Post".to_string(),
            "List-Unsubscribe=One-Click".to_string(),
        ));
        let where_ = postal.as_deref().unwrap_or("");
        // The wording comes from the account's own setting, so it is edited in ONE place and every
        // email carries it. Empty means the platform wording.
        let reason_txt = reason_line
            .as_deref()
            .map(|r| format!("{r}\n"))
            .unwrap_or_default();
        let reason_html = reason_line
            .as_deref()
            .map(|r| format!("{}\n", html_escape(r)))
            .unwrap_or_default();
        footer_text = format!(
            "\n\n--\n{account}{sep}{where_}\n{reason_txt}{link_label}: {url}\n",
            sep = if where_.is_empty() { "" } else { " · " }
        );
        footer_html = format!(
            "<hr style=\"border:0;border-top:1px solid #e5e7eb;margin:28px 0 12px\">\
             <p style=\"font:13px/1.5 system-ui,-apple-system,sans-serif;color:#6b7280;margin:0\">\
             {account}{sep}{where_}<br>\
             {reason_html}<a href=\"{url}\" style=\"color:#4f46e5\">{link_label}</a></p>",
            sep = if where_.is_empty() { "" } else { " · " }
        );
        // THE EMAIL FOOTER SURFACE (fleet legal library plumbing, 2026-12-15): read from the ONE
        // resolver at send time — surface override -> item override -> account default -> sample.
        // No email template carries its own copy of the legal wording.
        if let Ok(doc) =
            crate::legal_library::resolve_surface(db, tenant_id, "email_footer", None, true).await
        {
            let legal = doc.body.trim();
            if !legal.is_empty() {
                footer_text.push_str(&format!("\n{legal}\n"));
                footer_html.push_str(&format!(
                    "<p style=\"font:12px/1.5 system-ui,-apple-system,sans-serif;color:#6b7280;margin:8px 0 0\">{}</p>",
                    html_escape(legal)
                ));
            }
        }
    }

    Gate {
        blocked,
        undeliverable,
        headers,
        footer_html,
        footer_text,
        settings: row
            .as_ref()
            .map(|(_, s)| s.clone())
            .unwrap_or_else(|| json!({})),
    }
}

/// Sending isolation (2026-11-19). Measured before this: every account without its own domain sends
/// on the platform's shared identity, so one careless sender stains the name that carries everybody
/// else's receipts and replies. The fix is not to refuse them — most accounts have no domain yet and
/// their mail is legitimate — it is to make the shared identity a SMALL allowance and the account's
/// own identity a large one, with the reason stated in the refusal the account can read.
pub struct Quota {
    /// Ceilings, overridable per account in `tenants.settings->'compliance'`.
    pub daily: i64,
    pub hourly: i64,
    pub shared_identity: bool,
}

fn setting_i64(settings: &Value, key: &str) -> Option<i64> {
    settings
        .get("compliance")
        .and_then(|c| c.get(key))
        .and_then(|v| v.as_i64())
}

/// The allowance for this account and this class. `shared` means the message would leave on the
/// platform's own identity, which is a shared reputation and therefore a much smaller allowance.
pub fn quota_for(mail_class: &str, shared: bool, settings: &Value) -> Option<Quota> {
    if mail_class == CLASS_TRANSACTIONAL {
        return None; // receipts and resets are never capped — a cap there is an outage
    }
    let (d_key, h_key) = if shared {
        ("shared_daily_cap", "shared_hourly_cap")
    } else {
        ("bulk_daily_cap", "bulk_hourly_cap")
    };
    let defaults = if shared { (100, 30) } else { (2000, 400) };
    let daily = setting_i64(settings, d_key).unwrap_or(defaults.0);
    let hourly = setting_i64(settings, h_key).unwrap_or(defaults.1);
    Some(Quota {
        daily,
        hourly,
        shared_identity: shared,
    })
}

/// How much of that allowance is already spent. Counted from the send log, never from a counter column
/// that could drift from the rows it claims to summarise.
pub async fn spent(db: &PgPool, tenant_id: Uuid, mail_class: &str) -> (i64, i64) {
    let row = sqlx::query_as::<_, (i64, i64)>(
        "SELECT
            count(*) FILTER (WHERE created_at > now() - interval '24 hours'),
            count(*) FILTER (WHERE created_at > now() - interval '1 hour')
           FROM email_message_log
          WHERE tenant_id = $1 AND mail_class = $2 AND status = 'sent'",
    )
    .bind(tenant_id)
    .bind(if mail_class == "all" {
        CLASS_BULK
    } else {
        mail_class
    })
    .fetch_one(db)
    .await
    .unwrap_or((0, 0));
    row
}

/// Reputation watchdog: an account whose mail is drawing complaints or hard bounces has its bulk lane
/// paused BEFORE the shared pool is damaged. Rates are computed from the event ledger; an account with
/// no events yet is never paused (silence is not evidence).
pub async fn watchdog(db: &PgPool, tenant_id: Uuid) -> Option<String> {
    let row = sqlx::query_as::<_, (i64, i64, i64, i64)>(
        "SELECT
            count(*) FILTER (WHERE ee.event = 'delivered'),
            count(*) FILTER (WHERE ee.event = 'bounced'),
            count(*) FILTER (WHERE ee.event = 'complained'),
            (SELECT count(*) FROM email_message_log ml
              WHERE ml.tenant_id = $1 AND ml.status = 'sent'
                AND ml.created_at > now() - interval '30 days')
           FROM email_events ee
          WHERE ee.tenant_id = $1 AND ee.occurred_at > now() - interval '30 days'",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await
    .unwrap_or((0, 0, 0, 0));

    let (delivered, bounced, complained, sent) = row;
    let denom = if sent > 0 { sent as f64 } else { 0.0 };
    if denom == 0.0 {
        return None;
    }
    let bounce_rate = (bounced as f64 / denom) * 100.0;
    let complaint_rate = (complained as f64 / denom) * 100.0;
    // 5% bounces is a broken list, 0.3% complaints is a mailbox provider's hard ceiling.
    if complaint_rate >= 0.3 {
        return Some(format!(
            "bulk sending paused: {complaint_rate:.2}% of this account's mail is being reported as \
             spam (the ceiling is 0.30%). Clear the list and reply to support to resume."
        ));
    }
    if bounce_rate >= 5.0 && delivered + bounced >= 20 {
        return Some(format!(
            "bulk sending paused: {bounce_rate:.1}% of this account's mail bounced — that is a list \
             problem, not a sending problem. Clean the addresses and reply to support to resume."
        ));
    }
    None
}

// ── public surface: the opt-out itself ────────────────────────────────────────────────────────────

/// The words on the opt-out page. Every field is editable per account
/// (`tenants.settings->'compliance'->'unsubscribe_page'`) so a customer's opt-out page speaks in their
/// own voice; anything they have not set falls back to the platform's wording. Never empty: an opt-out
/// page with no explanation is worse than a plain one.
pub struct PageCopy {
    pub title: String,
    pub intro: String,
    pub all_label: String,
    pub button_label: String,
    pub done_title: String,
    pub done_body: String,
}

fn copy_field(settings: &Value, key: &str) -> Option<String> {
    settings
        .get("compliance")
        .and_then(|c| c.get("unsubscribe_page"))
        .and_then(|u| u.get(key))
        .and_then(|v| v.as_str())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub fn page_copy(settings: &Value, address: &str) -> PageCopy {
    let defaults = |k: &str| match k {
        "title" => format!("Mail preferences for {address}"),
        "intro" => "Choose what you would like to stop receiving. Messages you need — receipts, \
                    password resets, security notices — keep working."
            .to_string(),
        "all_label" => "Unsubscribe from everything".to_string(),
        "button_label" => "Save my choices".to_string(),
        "done_title" => "You're unsubscribed".to_string(),
        "done_body" => "That change is saved. Nothing else to do.".to_string(),
        _ => String::new(),
    };
    PageCopy {
        title: copy_field(settings, "title").unwrap_or_else(|| defaults("title")),
        intro: copy_field(settings, "intro").unwrap_or_else(|| defaults("intro")),
        all_label: copy_field(settings, "all_label").unwrap_or_else(|| defaults("all_label")),
        button_label: copy_field(settings, "button_label")
            .unwrap_or_else(|| defaults("button_label")),
        done_title: copy_field(settings, "done_title").unwrap_or_else(|| defaults("done_title")),
        done_body: copy_field(settings, "done_body").unwrap_or_else(|| defaults("done_body")),
    }
}

async fn tenant_settings(db: &PgPool, tenant_id: Uuid) -> Value {
    sqlx::query_scalar::<_, Value>(
        "SELECT coalesce(settings, '{}'::jsonb) FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .unwrap_or_else(|| json!({}))
}

/// The campaigns THIS address is actually in, read from the account's own campaign rows. Names come
/// from `email_campaigns.name`, so the page can never show a campaign the customer renamed or deleted,
/// and one account's campaigns can never appear on another account's page.
pub async fn campaigns_for(db: &PgPool, tenant_id: Uuid, address: &str) -> Vec<(Uuid, String)> {
    sqlx::query_as::<_, (Uuid, String)>(
        "SELECT c.id, c.name
           FROM email_campaigns c
           JOIN email_campaign_enrollments e ON e.campaign_id = c.id
           JOIN contacts ct ON ct.id = e.entity_id AND ct.tenant_id = c.tenant_id
          WHERE c.tenant_id = $1
            AND e.entity_type = 'contact'
            AND lower(trim(ct.email)) = $2
          GROUP BY c.id, c.name
          ORDER BY c.name",
    )
    .bind(tenant_id)
    .bind(normalise(address))
    .fetch_all(db)
    .await
    .unwrap_or_default()
}

/// Has this address opted out of this campaign? The single question a campaign sender must ask.
pub async fn campaign_opted_out(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
    campaign_id: Uuid,
) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM email_campaign_optouts
          WHERE tenant_id = $1 AND address = $2 AND campaign_id = $3",
    )
    .bind(tenant_id)
    .bind(normalise(address))
    .bind(campaign_id)
    .fetch_one(db)
    .await
    .unwrap_or(0)
        > 0
}

async fn opt_into_campaign_off(
    db: &PgPool,
    tenant_id: Uuid,
    address: &str,
    campaign_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO email_campaign_optouts (tenant_id, address, campaign_id, source)
         VALUES ($1, $2, $3, 'unsubscribe_page')
         ON CONFLICT (tenant_id, address, campaign_id) DO NOTHING",
    )
    .bind(tenant_id)
    .bind(normalise(address))
    .bind(campaign_id)
    .execute(db)
    .await?;
    Ok(())
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A complete document, not a fragment: this is the one page a stranger sees from this product, and
/// an unstyled fragment with no `<html>` element renders differently in every mailbox browser there is.
fn page_shell(title: &str, inner: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex,nofollow\">\
         <title>{}</title></head>\
         <body style=\"margin:0;background:#fff\">\
         <div style=\"font:16px/1.6 system-ui,-apple-system,Segoe UI,sans-serif;max-width:560px;\
         margin:10vh auto;padding:0 20px;color:#111\">{}</div></body></html>",
        html_escape(title),
        inner
    )
}

/// `GET` — the page a person actually lands on. No login, no session: the signed token in the link is
/// the whole credential, and it names one account and one address.
async fn show_unsubscribe(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let Some((tenant_id, address, mail_class)) = verify_token(&token) else {
        return (
            StatusCode::GONE,
            Html(page_shell(
                "Link expired",
                "<h1 style=\"font-size:1.2rem\">This link is not valid</h1><p>Reply to any message \
                 from this sender and ask them to remove you.</p>",
            )),
        )
            .into_response();
    };

    let settings = tenant_settings(&state.db, tenant_id).await;
    let copy = page_copy(&settings, &normalise(&address));
    let campaigns = campaigns_for(&state.db, tenant_id, &address).await;

    let mut rows = String::new();
    for (id, name) in &campaigns {
        rows.push_str(&format!(
            "<label style=\"display:flex;gap:10px;align-items:flex-start;padding:10px 0;\
             border-bottom:1px solid #eee\"><input type=checkbox name=\"campaign\" value=\"{id}\" \
             style=\"margin-top:4px\"><span>{name}</span></label>",
            id = id,
            name = html_escape(name)
        ));
    }
    // The campaign list is only shown when there IS one; a person who is in no campaign still gets the
    // "everything" choice, which is the only thing that can be true for them.
    let campaign_block = if rows.is_empty() {
        String::new()
    } else {
        format!(
            "<p style=\"color:#555;margin:0 0 4px\">Campaigns you are in:</p>{}<div style=\"height:12px\">\
             </div>",
            rows
        )
    };
    let everything_label = html_escape(&copy.all_label);
    let button = html_escape(&copy.button_label);
    let _ = mail_class; // the class the link was mailed for; the page offers the widest honest choice

    let body = format!(
        "<h1 style=\"font-size:1.25rem;margin:0 0 8px\">{title}</h1>\
         <p style=\"color:#555;margin:0 0 20px\">{intro}</p>\
         <form method=post action=\"/api/public/unsubscribe/{token}\">{campaign_block}\
         <label style=\"display:flex;gap:10px;align-items:flex-start;padding:12px 0\">\
         <input type=checkbox name=\"everything\" value=\"1\" style=\"margin-top:4px\">\
         <span><strong>{everything_label}</strong></span></label>\
         <button style=\"font:inherit;padding:12px 22px;border:0;border-radius:8px;background:#4f46e5;\
         color:#fff;cursor:pointer;margin-top:8px\">{button}</button></form>",
        title = html_escape(&copy.title),
        intro = html_escape(&copy.intro),
        token = token,
    );

    (
        StatusCode::OK,
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Html(page_shell(&copy.title, &body)),
    )
        .into_response()
}

/// `POST` — both arms land here.
///
/// * A browser submits the form (checkbox choices), so the body is urlencoded.
/// * A mailbox provider's one-click button posts RFC 8058's `List-Unsubscribe=One-Click` with no human,
///   and some providers post JSON. Both mean "stop everything", which is the only thing a provider can
///   consent to on the person's behalf.
async fn one_click(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some((tenant_id, address, mail_class)) = verify_token(&token) else {
        return (StatusCode::GONE, Json(json!({ "error": "invalid link" }))).into_response();
    };

    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    let mut everything = false;
    let mut campaigns: Vec<Uuid> = Vec::new();
    let is_form = content_type.contains("application/x-www-form-urlencoded");

    if is_form {
        if let Ok(fields) = serde_urlencoded::from_bytes::<Vec<(String, String)>>(&body) {
            for (key, value) in fields {
                match key.as_str() {
                    "everything" => everything = true,
                    "campaign" => {
                        if let Ok(id) = value.parse::<Uuid>() {
                            campaigns.push(id);
                        }
                    }
                    _ => {}
                }
            }
        }
    } else {
        // JSON or the provider's one-click post both mean the widest choice available.
        everything = true;
        if let Ok(parsed) = serde_json::from_slice::<Value>(&body) {
            if let Some(list) = parsed.get("campaigns").and_then(|v| v.as_array()) {
                everything = false;
                for v in list {
                    if let Some(id) = v.as_str().and_then(|s| s.parse::<Uuid>().ok()) {
                        campaigns.push(id);
                    }
                }
            }
            if parsed.get("campaigns").is_none() {
                everything = true;
            }
        }
    }

    if !everything && campaigns.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "nothing selected" })),
        )
            .into_response();
    }

    if everything {
        let stored_class = if mail_class == CLASS_TRANSACTIONAL {
            "all"
        } else {
            mail_class.as_str()
        };
        if let Err(e) = suppress(
            &state.db,
            tenant_id,
            &address,
            "unsubscribed",
            stored_class,
            "one_click",
        )
        .await
        {
            tracing::error!("unsubscribe failed for tenant {tenant_id}: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "could not record the opt-out" })),
            )
                .into_response();
        }
    }

    // A campaign choice is always written for THIS account and THIS address only.
    for campaign_id in &campaigns {
        let owned: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM email_campaigns WHERE id = $1 AND tenant_id = $2")
                .bind(campaign_id)
                .bind(tenant_id)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten();
        if owned.is_none() {
            // A campaign id that this account does not own is ignored, never honoured: the page must
            // not become a way to write into another tenant's rows.
            continue;
        }
        if let Err(e) = opt_into_campaign_off(&state.db, tenant_id, &address, *campaign_id).await {
            tracing::error!("campaign opt-out failed for tenant {tenant_id}: {e}");
        }
    }

    if !everything && campaigns.is_empty() {
        return (StatusCode::OK, Json(json!({ "unsubscribed": false }))).into_response();
    }

    if is_form {
        let settings = tenant_settings(&state.db, tenant_id).await;
        let copy = page_copy(&settings, &normalise(&address));
        let inner = format!(
            "<h1 style=\"font-size:1.2rem\">{}</h1><p style=\"color:#555\">{}</p>",
            html_escape(&copy.done_title),
            html_escape(&copy.done_body)
        );
        return (
            StatusCode::OK,
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Html(page_shell(&copy.done_title, &inner)),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(json!({
            "unsubscribed": everything,
            "campaigns_stopped": campaigns.len(),
            "address": normalise(&address)
        })),
    )
        .into_response()
}

// ── authenticated surface: what the operator sees ─────────────────────────────────────────────────

/// The account the caller is signed into — the same claim every other authenticated handler reads.
fn tenant_of(c: &Claims) -> Option<Uuid> {
    c.aid.parse().ok()
}

async fn overview(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    claims: Option<Extension<Claims>>,
) -> Response {
    let Some(tenant_id) =
        account_from(&state, &headers, claims.as_ref().map(|Extension(c)| c)).await
    else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };
    let days: i64 = 30;
    Json(json!({
        "rates": rates(&state.db, tenant_id, days).await,
        "suppressed": sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM email_suppressions WHERE tenant_id = $1")
            .bind(tenant_id).fetch_one(&state.db).await.unwrap_or(0),
        "suppressed_last_30d": sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM email_suppressions WHERE tenant_id = $1 AND created_at > now() - interval '30 days'")
            .bind(tenant_id).fetch_one(&state.db).await.unwrap_or(0),
    }))
    .into_response()
}

/// The vocabulary the database enforces (`email_suppressions_reason_check`, migration 181). The door
/// answers 400 with this list for anything else, because the CHECK would otherwise turn a caller's
/// typo into a 500 that names no cause. The list is deliberately NOT widened: these five are how a
/// hard bounce or a complaint is told apart from a preference, and a bounce is never lifted as if it
/// were an opt-out.
const SUPPRESSION_REASONS: [&str; 5] = [
    "unsubscribed",
    "hard_bounce",
    "complaint",
    "manual",
    "provider",
];

/// `email_suppressions_mail_class_check` — the same rule for the scope a suppression covers.
const SUPPRESSION_MAIL_CLASSES: [&str; 4] = ["all", "bulk", "notification", "transactional"];

#[derive(Deserialize)]
struct ManualSuppression {
    address: String,
    #[serde(default)]
    mail_class: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

/// The account this request acts on, from EITHER door (David, 2026-11-27): a console session carries
/// `Claims`, and a full-access issued key is resolved to the same account. Before this, the reads below
/// were session-only, so an outside verifier holding a full key was refused - he could confirm a route
/// was MOUNTED and never read what it said.
async fn account_from(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    claims: Option<&Claims>,
) -> Option<Uuid> {
    if let Some(c) = claims {
        if let Some(t) = tenant_of(c) {
            return Some(t);
        }
    }
    crate::external_api::resolve_key(state, headers)
        .await
        .ok()
        .map(|(tenant_id, _)| tenant_id)
}

/// `d***@gmail.com` — enough to recognise an entry, not enough to harvest the suppression list.
/// Deliberately lossy in ONE direction: there is no unmask route, and the CSV arm below refuses.
fn mask_address(address: &str) -> String {
    match address.split_once('@') {
        Some((local, domain)) if !local.is_empty() => {
            let head: String = local.chars().take(1).collect();
            format!("{head}***@{domain}")
        }
        _ => "***".to_string(),
    }
}

async fn list_suppressions(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    claims: Option<Extension<Claims>>,
) -> Response {
    let Some(tenant_id) =
        account_from(&state, &headers, claims.as_ref().map(|Extension(c)| c)).await
    else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };
    let rows = sqlx::query_as::<
        _,
        (
            Uuid,
            String,
            String,
            String,
            Option<String>,
            chrono::DateTime<chrono::Utc>,
        ),
    >(
        "SELECT id, address, mail_class, reason, source, created_at FROM email_suppressions
          WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 1000",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(id, address, mail_class, reason, source, created_at)| {
            json!({
                "id": id,
                // MASKED (CEO constraint, 2026-11-27: "no export of suppressed addresses"). An
                // operator needs to recognise an entry, not to harvest the list; the full address is
                // never returned here and is never bulk-exportable.
                "address": mask_address(&address),
                "mail_class": mail_class,
                "reason": reason,
                "source": source,
                "created_at": created_at
            })
        })
        .collect();
    Json(json!({ "suppressions": items })).into_response()
}

async fn add_suppression(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<ManualSuppression>,
) -> Response {
    let Some(tenant_id) = tenant_of(&c) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };
    let mail_class = body
        .mail_class
        .unwrap_or_else(|| "all".to_string())
        .trim()
        .to_lowercase();
    let reason = body
        .reason
        .unwrap_or_else(|| "manual".to_string())
        .trim()
        .to_lowercase();
    if !body.address.contains('@') {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "not an address" })),
        )
            .into_response();
    }
    // The database's own vocabulary, enforced here so a caller's typo is a named 400 instead of a
    // 500 from the CHECK constraint. The CHECK stays as the backstop for every other writer.
    if !SUPPRESSION_REASONS.contains(&reason.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "unknown reason", "allowed": SUPPRESSION_REASONS })),
        )
            .into_response();
    }
    if !SUPPRESSION_MAIL_CLASSES.contains(&mail_class.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "unknown mail class", "allowed": SUPPRESSION_MAIL_CLASSES })),
        )
            .into_response();
    }
    match suppress(
        &state.db,
        tenant_id,
        &body.address,
        &reason,
        &mail_class,
        "console",
    )
    .await
    {
        Ok(()) => (StatusCode::OK, Json(json!({ "suppressed": true }))).into_response(),
        Err(e) => {
            tracing::error!("manual suppression failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "not recorded" })),
            )
                .into_response()
        }
    }
}

async fn remove_suppression(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> Response {
    let Some(tenant_id) = tenant_of(&c) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };
    // Tenant-scoped on the write itself: one account can never lift another's suppression.
    // Rows affected is the whole verdict: `remove` of an id that belongs to another tenant (or that
    // does not exist) is NOT a no-op success — it answers 404, so the console can tell "lifted" from
    // "never yours", and the tenancy boundary is visible instead of silently unaddressable.
    let done = sqlx::query("DELETE FROM email_suppressions WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(tenant_id)
        .execute(&state.db)
        .await
        .map(|r| r.rows_affected())
        .unwrap_or(0);
    if done == 0 {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "no such suppression in this account" })),
        )
            .into_response();
    }
    Json(json!({ "removed": done })).into_response()
}

/// A plain addresses CSV — the download a customer takes to an address-verification service. One
/// address per line, no other columns, so it pastes into any checker.
async fn addresses_csv(State(state): State<AppState>, Extension(c): Extension<Claims>) -> Response {
    let Some(tenant_id) = tenant_of(&c) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };
    let rows = sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT lower(trim(email)) FROM contacts
          WHERE tenant_id = $1 AND email IS NOT NULL AND trim(email) <> ''
          ORDER BY 1",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let mut out = String::from("email\n");
    for a in &rows {
        out.push_str(a);
        out.push('\n');
    }
    csv_response("contact-addresses.csv", out)
}

/// The suppression list as a CSV, for a customer's own records.
/// REFUSED (CEO constraint, 2026-11-27: "no export of suppressed addresses"). A suppression list is a
/// record of people who asked not to be mailed; a file that leaves the building with all of their
/// addresses in it is a liability with no operational use - the read path lists entries masked, with
/// reason, source and timestamp, which is what an operator actually needs.
async fn suppressions_csv(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
) -> Response {
    let _ = (&state, &c);
    (
        StatusCode::GONE,
        Json(json!({
            "error": "suppressed addresses are not exportable",
            "detail": "the suppression list is readable at /api/mail-compliance/suppressions with each address masked; there is no bulk export by design"
        })),
    )
        .into_response()
}

#[allow(dead_code)]
async fn suppressions_csv_withdrawn(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
) -> Response {
    let Some(tenant_id) = tenant_of(&c) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };
    let rows = sqlx::query_as::<
        _,
        (
            String,
            String,
            String,
            Option<String>,
            chrono::DateTime<chrono::Utc>,
        ),
    >(
        "SELECT address, mail_class, reason, source, created_at FROM email_suppressions
          WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let mut out = String::from("address,scope,reason,source,recorded_at\n");
    for (address, mail_class, reason, source, created_at) in rows {
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            address,
            mail_class,
            reason,
            source.unwrap_or_default(),
            created_at.to_rfc3339()
        ));
    }
    csv_response("unsubscribes.csv", out)
}

#[derive(Deserialize)]
struct PageCopyIn {
    title: Option<String>,
    intro: Option<String>,
    all_label: Option<String>,
    button_label: Option<String>,
    done_title: Option<String>,
    done_body: Option<String>,
    /// The words next to the unsubscribe link in EVERY outgoing email (not the opt-out page).
    link_label: Option<String>,
    reason_line: Option<String>,
}

/// "This tenant's owner, or a platform operator" — through the ONE helper that already knows the
/// platform carries three role vocabularies (`owner`, `account_owner`/`admin`, `agency_admin`).
///
/// Measured live 2026-11-19: comparing against `account_owner | admin` alone answered 403 to a REAL
/// account owner whose row says `owner`, i.e. it locked out every customer on the platform while
/// reading correctly. The same defect had already been found once in `native_apps::connect_app`.
fn is_manager(c: &Claims) -> bool {
    crate::auth::middleware::is_account_admin(&c.role)
}

/// `GET /api/mail-compliance/unsubscribe-page` — what the opt-out page will say, plus how many
/// campaigns the account has (the page lists only the ones a person is actually in).
async fn get_unsubscribe_page(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
) -> Response {
    let Some(tenant_id) = tenant_of(&c) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };
    let settings = tenant_settings(&state.db, tenant_id).await;
    let copy = page_copy(&settings, "<the address>");
    // The footer every outgoing email carries — read here so the same screen edits the link, the page
    // it opens, and the words around the link.
    let footer = settings
        .get("compliance")
        .and_then(|c| c.get("footer"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let row = sqlx::query_as::<
        _,
        (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ),
    >(
        "SELECT
            settings->'compliance'->'unsubscribe_page'->>'title',
            settings->'compliance'->'unsubscribe_page'->>'intro',
            settings->'compliance'->'unsubscribe_page'->>'all_label',
            settings->'compliance'->'unsubscribe_page'->>'button_label',
            settings->'compliance'->'unsubscribe_page'->>'done_title',
            settings->'compliance'->'unsubscribe_page'->>'done_body'
           FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten()
    .unwrap_or((None, None, None, None, None, None));

    Json(json!({
        // The every-email footer, so the same screen reads and writes it.
        "footer": {
            "link_label": footer.get("link_label").and_then(|v| v.as_str()).unwrap_or(""),
            "reason_line": footer.get("reason_line").and_then(|v| v.as_str()).unwrap_or(""),
        },
        "effective": {
            "title": copy.title, "intro": copy.intro, "all_label": copy.all_label,
            "button_label": copy.button_label, "done_title": copy.done_title,
            "done_body": copy.done_body,
        },
        "overrides": {
            "title": row.0, "intro": row.1, "all_label": row.2,
            "button_label": row.3, "done_title": row.4, "done_body": row.5,
        },
        "can_edit": is_manager(&c),
        "campaigns": sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM email_campaigns WHERE tenant_id = $1",)
            .bind(tenant_id).fetch_one(&state.db).await.unwrap_or(0),
    }))
    .into_response()
}

/// `PUT /api/mail-compliance/unsubscribe-page` — the account's own words on its own opt-out page.
/// Emptying a field restores the platform default rather than leaving a blank page.
async fn put_unsubscribe_page(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<PageCopyIn>,
) -> Response {
    let Some(tenant_id) = tenant_of(&c) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };
    if !is_manager(&c) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "only the account owner or an admin can change this page" })),
        )
            .into_response();
    }
    // Empty means "use the platform wording": storing an empty string would render a page with no
    // explanation, which is a worse opt-out page than the one it replaced.
    let clean = |v: Option<String>, max: usize| -> Option<String> {
        v.map(|s| s.trim().chars().take(max).collect::<String>())
            .filter(|s| !s.is_empty())
    };
    let patch = json!({
        "title": clean(body.title, 120),
        "intro": clean(body.intro, 600),
        "all_label": clean(body.all_label, 120),
        "button_label": clean(body.button_label, 60),
        "done_title": clean(body.done_title, 120),
        "done_body": clean(body.done_body, 600),
    });
    // The footer wording, with the same "empty restores the platform default" rule.
    let footer_patch = json!({
        "link_label": clean(body.link_label, 60),
        "reason_line": clean(body.reason_line, 200),
    });
    // Written field by field: a null clears that override and the default comes back.
    // jsonb_set only creates the LAST key of a path: a path whose INTERMEDIATE key does not exist yet
    // returns the document unchanged, silently. Measured live 2026-11-19 — the save answered 200, the
    // UPDATE reported one row, and the row was byte-identical, because `compliance` did not exist yet
    // under `settings`. Writing the top-level key in ONE step is therefore the only correct form here
    // (the same trap is documented in src/account/branding.rs).
    let result = sqlx::query(
        "UPDATE tenants
            SET settings = jsonb_set(
                  coalesce(settings, '{}'::jsonb),
                  '{compliance}',
                  coalesce(settings->'compliance', '{}'::jsonb)
                    || jsonb_build_object(
                         'unsubscribe_page',
                         coalesce(settings->'compliance'->'unsubscribe_page', '{}'::jsonb) || $2::jsonb,
                         -- THE WORDS IN EVERY OUTGOING EMAIL (David, 2026-11-23): saved beside the
                         -- opt-out page copy, read by the one compliance gate every send passes, so
                         -- editing them here changes every email at once.
                         'footer',
                         coalesce(settings->'compliance'->'footer', '{}'::jsonb) || $3::jsonb
                       ),
                  true)
          WHERE id = $1",
    )
    .bind(tenant_id)
    .bind(patch)
    .bind(footer_patch)
    .execute(&state.db)
    .await;
    match result {
        Ok(_) => {
            // A cleared field must actually disappear, so the default returns. jsonb `||` keeps nulls,
            // and a stored null is not "unset" for the reader above — strip them in a second pass.
            let _ = sqlx::query(
                "UPDATE tenants SET settings = jsonb_strip_nulls(settings) WHERE id = $1",
            )
            .bind(tenant_id)
            .execute(&state.db)
            .await;
            let settings = tenant_settings(&state.db, tenant_id).await;
            let copy = page_copy(&settings, "<the address>");
            Json(json!({
                "saved": true,
                "effective": {
                    "title": copy.title, "intro": copy.intro, "all_label": copy.all_label,
                    "button_label": copy.button_label, "done_title": copy.done_title,
                    "done_body": copy.done_body,
                }
            }))
            .into_response()
        }
        Err(e) => {
            tracing::error!("unsubscribe page copy save failed for tenant {tenant_id}: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "not saved" })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct LanesIn {
    automation_host: Option<String>,
    calendar_host: Option<String>,
}

/// A hostname the account may claim for a lane: a plain DNS name, no scheme, no path, no port.
fn clean_host(v: Option<String>) -> Option<String> {
    let h = v?.trim().to_lowercase();
    if h.is_empty() {
        return None;
    }
    let ok = h.len() <= 253
        && h.contains('.')
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !h.starts_with('.')
        && !h.ends_with('.')
        && !h.starts_with('-');
    if ok {
        Some(h)
    } else {
        None
    }
}

/// Is this host a subdomain of a domain the account has actually claimed? A lane runs on the
/// customer's OWN name or not at all — otherwise the screen would let one account advertise an address
/// on somebody else's domain.
fn under_claimed_domain(host: &str, claimed: &[String]) -> bool {
    claimed.iter().any(|d| {
        let d = d.trim().to_lowercase();
        !d.is_empty() && (host == d || host.ends_with(&format!(".{d}")))
    })
}

async fn resolves(host: &str) -> bool {
    match tokio::net::lookup_host((host, 443)).await {
        Ok(mut addrs) => addrs.next().is_some(),
        Err(_) => false,
    }
}

/// Is the AUTOMATION lane ready? Pure decision, so both directions are pinned by unit tests.
///
/// Two proofs count, and the second is the one a Mailgun sending subdomain actually passes:
///   * the host is itself a domain row the account claimed AND it resolves (unchanged); or
///   * the host sits under a domain the account claimed AND Mailgun reports it ACTIVE — asked with
///     the same credential the automation lane sends with. A Mailgun sending subdomain carries no
///     address record (it never serves HTTP), so resolution can never prove one: send.zaarhub.com
///     was ACTIVE and delivering while this screen read `waiting_on_records` (kanban t_d8b4bab4).
///
/// `provider_active == None` is UNDETERMINED (no credential, 401, 5xx, network) and is never ready.
fn automation_lane_ready(
    claimed_row_resolves: bool,
    under_claimed: bool,
    provider_active: Option<bool>,
) -> bool {
    claimed_row_resolves || (under_claimed && provider_active == Some(true))
}

/// `GET /api/mail-compliance/domains` — one domain, three lanes (David, 2026-11-18).
///
/// The INBOX lane is the domain the account already verified for mail; the AUTOMATION lane is a
/// subdomain of it that carries campaigns so a bad blast cannot damage the name that carries replies;
/// the CALENDAR lane is the host a public booking page is advertised on. Each lane answers for itself:
/// a lane is offered only when its OWN records verify.
async fn get_domains(State(state): State<AppState>, Extension(c): Extension<Claims>) -> Response {
    let Some(tenant_id) = tenant_of(&c) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };

    let rows = sqlx::query_as::<_, (String, Option<String>, bool)>(
        "SELECT domain, inbound_provider, verified FROM private_email_domains
          WHERE tenant_id = $1 ORDER BY created_at",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let settings = tenant_settings(&state.db, tenant_id).await;
    let chosen = |lane: &str, key: &str| -> Option<String> {
        settings
            .get("domains")
            .and_then(|d| d.get(lane))
            .and_then(|l| l.get(key))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    };

    let claimed: Vec<String> = rows.iter().map(|(d, _, _)| d.clone()).collect();
    let primary = claimed.first().cloned();

    let inbox: Vec<Value> = rows
        .iter()
        .map(|(domain, provider, verified)| {
            json!({
                "domain": domain,
                "provider": provider,
                "verified": verified,
                "state": if *verified { "active" } else { "waiting_on_records" },
            })
        })
        .collect();

    // Automation: a subdomain of the account's own domain. Never the root — that is the whole point.
    let automation_host =
        chosen("automation", "host").or_else(|| primary.as_ref().map(|d| format!("mg.{d}")));
    // TWO ways a host can be proven for sending, and the second is the one a Mailgun sending
    // subdomain actually passes:
    //   1. the host is itself a domain row the account claimed AND it resolves (unchanged); or
    //   2. the host sits under a domain the account claimed AND Mailgun reports it ACTIVE with the
    //      credential the automation lane sends with — no address record required, because a
    //      sending subdomain never serves HTTP (kanban t_d8b4bab4).
    let (automation_verified, automation_proven_by): (bool, Vec<&'static str>) =
        match automation_host.as_deref() {
            Some(h) => {
                let host_claimed = claimed.iter().any(|d| d.eq_ignore_ascii_case(h));
                let claimed_row_resolves = host_claimed && resolves(h).await;
                let under = under_claimed_domain(h, &claimed);
                let provider_active = if !claimed_row_resolves && under {
                    let base = crate::communications::providers::automation_base_domain(
                        &state.db, tenant_id, h,
                    )
                    .await;
                    crate::communications::providers::automation_host_is_mailgun_active(
                        &state.db, tenant_id, &base, h,
                    )
                    .await
                } else {
                    None
                };
                let ready = automation_lane_ready(claimed_row_resolves, under, provider_active);
                let labels = if claimed_row_resolves {
                    vec!["address"]
                } else if ready {
                    vec!["mailgun"]
                } else {
                    Vec::new()
                };
                (ready, labels)
            }
            None => (false, Vec::new()),
        };
    let automation = json!({
        "lane": "automation",
        "host": automation_host,
        "state": if primary.is_none() {
            "needs_a_domain"
        } else if automation_verified {
            "active"
        } else {
            "waiting_on_records"
        },
        "proven_by": automation_proven_by,
        "why": "Campaigns and sequences send from here, so a bad blast cannot damage the name your \
                replies come from.",
        "records_hint": automation_host.as_ref().map(|h| json!([
            {"record": "TXT", "name": format!("{h}"), "value": "v=spf1 include:mailgun.org ~all"},
            {"record": "MX", "name": format!("{h}"), "value": "mxa.mailgun.org (priority 10) and mxb.mailgun.org (priority 10)"},
            {"record": "CNAME", "name": format!("email.{h}"), "value": "mailgun.org"},
            {"record": "TXT", "name": format!("k1._domainkey.{h}"), "value": "the DKIM value your provider shows for this subdomain"}
        ])),
    });

    // Calendar: the host a booking page is advertised on. Resolution is the whole test — a booking
    // page that does not resolve is a lost appointment, so it is never advertised early.
    let calendar_host =
        chosen("calendar", "host").or_else(|| primary.as_ref().map(|d| format!("booking.{d}")));
    let calendar_verified = match calendar_host.as_deref() {
        Some(h) => resolves(h).await,
        None => false,
    };
    let calendar = json!({
        "lane": "calendar",
        "host": calendar_host,
        "state": if primary.is_none() {
            "needs_a_domain"
        } else if calendar_verified {
            "active"
        } else {
            "waiting_on_records"
        },
        "why": "Public booking pages for your own customers. Until the name resolves, pages are served \
                on the platform host so nothing is ever dead.",
        "records_hint": calendar_host.as_ref().map(|h| json!([
            {"record": "CNAME", "name": format!("{h}"), "value": "inbox.coreswiftcrm.com"}
        ])),
    });

    Json(json!({
        "inbox": inbox,
        "automation": automation,
        "calendar": calendar,
        "can_edit": is_manager(&c),
    }))
    .into_response()
}

/// `PUT /api/mail-compliance/domains` — record the hostnames the account wants for its two optional
/// lanes. Only names under a domain the account has already claimed are accepted.
async fn put_domains(
    State(state): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(body): Json<LanesIn>,
) -> Response {
    let Some(tenant_id) = tenant_of(&c) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "no tenant" })),
        )
            .into_response();
    };
    if !is_manager(&c) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "only the account owner or an admin can change this" })),
        )
            .into_response();
    }
    let claimed: Vec<String> = sqlx::query_scalar::<_, String>(
        "SELECT domain FROM private_email_domains WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let automation = clean_host(body.automation_host);
    let calendar = clean_host(body.calendar_host);
    for (lane, host) in [("automation", &automation), ("calendar", &calendar)] {
        if let Some(h) = host {
            if !under_claimed_domain(h, &claimed) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": format!(
                            "the {lane} lane must be a subdomain of a domain this account has added"
                        )
                    })),
                )
                    .into_response();
            }
        }
    }

    let patch = json!({
        "automation": {"host": automation},
        "calendar": {"host": calendar},
    });
    let result = sqlx::query(
        "UPDATE tenants
            SET settings = jsonb_set(
                  coalesce(settings, '{}'::jsonb), '{domains}',
                  coalesce(settings->'domains', '{}'::jsonb) || $2::jsonb, true)
          WHERE id = $1",
    )
    .bind(tenant_id)
    .bind(&patch)
    .execute(&state.db)
    .await;
    match result {
        Ok(_) => {
            // A cleared lane must fall back to the suggested host, exactly like the page wording.
            let _ = sqlx::query(
                "UPDATE tenants SET settings = jsonb_strip_nulls(settings) WHERE id = $1",
            )
            .bind(tenant_id)
            .execute(&state.db)
            .await;
            Json(json!({ "saved": true })).into_response()
        }
        Err(e) => {
            tracing::error!("domain lane save failed for tenant {tenant_id}: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "not saved" })),
            )
                .into_response()
        }
    }
}

fn csv_response(name: &str, body: String) -> Response {
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
        .unwrap_or_else(|_| HeaderValue::from_static("attachment"));
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/csv; charset=utf-8"),
            ),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        body,
    )
        .into_response()
}

pub fn router(state: AppState) -> Router<AppState> {
    // SPLIT BY DOOR (David, 2026-11-27): the session layer below refuses anything that is not a console
    // JWT. That is right for every WRITE here, and wrong for the two READ arms an outside verifier
    // needs - a full-access issued key was refused with "Authentication required" even though the path
    // sits on the key surface, because this layer answered before the handler could resolve it.
    let session_only: Router<AppState> = Router::new()
        .route("/suppressions", post(add_suppression))
        .route("/suppressions/:id", delete(remove_suppression))
        .route("/suppressions.csv", get(suppressions_csv))
        .route("/addresses.csv", get(addresses_csv))
        .route(
            "/unsubscribe-page",
            get(get_unsubscribe_page).put(put_unsubscribe_page),
        )
        .route("/domains", get(get_domains).put(put_domains))
        // The session layer this surface never had (kanban t_bec0f198). Every handler below takes
        // `Extension<Claims>` and scopes by `tenant_of(&c)`, and the app-wide credential boundary
        // only REFUSES an anonymous caller — it does not put `Claims` on the request. Without this
        // layer every path answered 500 "Missing request extension: Claims", so the whole surface
        // was dead. Same layer, same order as every sibling module router.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ))
        .with_state(state.clone());

    // Key OR session. These two handlers take `Option<Extension<Claims>>` and fall back to an API
    // key, so they must NOT sit behind the refusing middleware above — and they must not sit behind
    // NO middleware either, which is what this pair shipped as until 2026-11-28: the extension was
    // never populated, so every signed-in caller was answered 401 "no tenant" (measured on the live
    // container with a valid platform-admin token) and the console's 401 arm then signed the
    // operator out. `session_claims_if_present` inserts verified claims when a bearer is present and
    // otherwise continues, leaving the key arm exactly as it was.
    let key_or_session: Router<AppState> = Router::new()
        .route("/suppressions", get(list_suppressions))
        .route("/overview", get(overview))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::session_claims_if_present,
        ));

    session_only.merge(key_or_session).with_state(state)
}

/// Merged at the ROOT of the app: these paths are their own namespace, and the opt-out arms are
/// deliberately anonymous (the token in the message IS the credential).
pub fn public_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/api/public/unsubscribe/:token",
            get(show_unsubscribe).post(one_click),
        )
        // The provider's own verdict stream. Anonymous by necessity and verified by signature —
        // the HMAC is the credential, and an unsigned body writes nothing.
        .route(
            "/api/webhooks/mailgun/events",
            post(webhook::mailgun_events),
        )
        .with_state(state)
}

#[cfg(test)]
mod suppression_mask_tests {
    use super::mask_address;

    /// The read path must let an operator RECOGNISE an entry without letting them harvest the list, so
    /// the mask keeps the domain and one character of the local part and nothing else.
    #[test]
    fn a_suppressed_address_is_masked_not_echoed() {
        assert_eq!(mask_address("dana.whitfield@gmail.com"), "d***@gmail.com");
        assert_eq!(mask_address("x@y.test"), "x***@y.test");
        assert_eq!(mask_address("not-an-address"), "***");
        assert_eq!(mask_address("@leading.at"), "***");
    }
}

#[cfg(test)]
mod recipient_tests {
    use super::*;

    /// The syntactic arms must refuse without touching a database: a lazy pool would panic on a real
    /// query, so a pass here also proves the decision is made before any connection is attempted.
    fn lazy() -> PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool")
    }

    #[tokio::test]
    async fn refuses_reserved_and_test_addresses() {
        let db = lazy();
        for bad in [
            "someone@example.com",
            "someone@example.invalid",
            "someone@thing.test",
            "someone@box.local",
            "lead.contract.qa.1796734710@coreswiftcrm.com",
            "zzprobe.tf55e6c98@example.dev",
            "selftest@coreswiftcrm.com",
        ] {
            let verdict = cannot_receive(&db, bad).await;
            assert!(
                verdict.is_some(),
                "{bad} must be refused before the provider"
            );
        }
    }

    #[tokio::test]
    async fn allows_an_ordinary_customer_address() {
        let db = lazy();
        // The hosted-domain arm cannot answer on a lazy pool, which must read as "no verdict", never
        // as a refusal: a database hiccup must not silence a real customer's mail.
        assert!(cannot_receive(&db, "buyer@gmail.com").await.is_none());
        assert!(cannot_receive(&db, "dispatch@someremotelogistics.com")
            .await
            .is_none());
    }
}
#[cfg(test)]
mod automation_lane_tests {
    use super::automation_lane_ready;

    /// send.zaarhub.com measured live 2026-12-26: NOT a claimed domain row, no A/AAAA record, and
    /// Mailgun reports it ACTIVE. Under the domain row that claimed zaarhub.com it must be READY.
    #[test]
    fn a_mailgun_active_sending_subdomain_is_ready_without_an_address_record() {
        assert!(automation_lane_ready(false, true, Some(true)));
    }

    /// The old path is untouched: a claimed domain row that resolves is still ready on its own.
    #[test]
    fn a_claimed_row_that_resolves_is_still_ready() {
        assert!(automation_lane_ready(true, true, None));
        assert!(automation_lane_ready(true, false, None));
    }

    /// Records genuinely absent / domain not on the sending account (mg.zaarhub.com and
    /// mg.bvpremiereproducts.com both answer 404 from Mailgun) must stay waiting.
    #[test]
    fn mailgun_saying_not_active_is_not_ready() {
        assert!(!automation_lane_ready(false, true, Some(false)));
    }

    /// Undetermined (no credential, 401, 5xx, network) is never ready.
    #[test]
    fn undetermined_is_not_ready() {
        assert!(!automation_lane_ready(false, true, None));
    }

    /// A host that is not under any domain the account claimed cannot be ready, even if Mailgun
    /// would call it active — the claim gate is what stops one account advertising another's name.
    #[test]
    fn a_host_outside_the_accounts_claims_is_never_ready() {
        assert!(!automation_lane_ready(false, false, Some(true)));
    }
}
