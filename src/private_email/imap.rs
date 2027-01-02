//! IMAP inbound retrieval for one mailbox (kanban t_19c299dd).
//!
//! Inbound was WEBHOOK-ONLY (Mailgun / SendGrid POST receivers). An account whose domain sits on
//! an ordinary SMTP mailbox could SEND from CoreSwift and never RECEIVE into it: the mail stayed in
//! the customer's own mailbox and the Shared Inbox stayed empty.
//!
//! This module is the second inbound MODE. It polls ONE mailbox's INBOX over IMAP, turns each new
//! RFC822 message into the same `Delivery` the webhook builds, and hands it to
//! [`super::webhook_handler::ingest_inbound`] — the ONE routing writer. There is deliberately no
//! second copy of the contact / ticket / event / auto-reply logic here: a poller that grew its own
//! copy would drift from the webhook within a release.
//!
//! Scope (stated, not silently widened):
//!   * password / app-password IMAP only — NO OAuth (Gmail/Microsoft) in this card;
//!   * POP3 is out of scope: every provider that offers POP3 offers IMAP, and POP3's
//!     delete-on-fetch semantics fight an archive;
//!   * read-only: the poller never marks, moves or deletes mail in the customer's mailbox. It asks
//!     for `BODY.PEEK[]` so not even the \Seen flag changes.
//!
//! Credential handling: the password is sealed by [`super::encryption`] (AES-256-GCM, per-tenant
//! key) before it reaches the row, is opened only in this process, and is never logged, echoed or
//! returned by a route.

use std::time::Duration;

use async_imap::Session;
use futures_util::StreamExt;
use uuid::Uuid;

use super::attachments::InboundFile;
use super::encryption;
use super::providers::InboundEmail;
use super::webhook_handler::{ingest_inbound, Delivery};
use crate::errors::AppError;
use crate::AppState;

/// No IMAP command may hang the worker tick.
const IO_TIMEOUT: Duration = Duration::from_secs(20);
/// How many new messages one pass may ingest before the next tick continues.
const BATCH_LIMIT: i64 = 50;
/// A box is due once its last poll is this old.
const POLL_GAP_SECS: i64 = 50;
/// A box whose last poll FAILED waits this long before it is tried again, so a wrong password or a
/// dead host can never become a hot loop against the customer's mail server.
const ERROR_BACKOFF_SECS: i64 = 300;

/// The four facts a connection needs. `tls` false is for a mailbox reachable only in the clear
/// (a local test server, or a provider that terminates TLS elsewhere); it is off by default.
#[derive(Debug, Clone)]
pub struct ImapConfig {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: String,
    pub password: String,
}

/// A plain or TLS byte stream, so `Session<T>` is one concrete type.
enum Transport {
    Plain(tokio::net::TcpStream),
    Tls(Box<tokio_native_tls::TlsStream<tokio::net::TcpStream>>),
}

impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Transport::Plain(_) => f.write_str("Transport::Plain"),
            Transport::Tls(_) => f.write_str("Transport::Tls"),
        }
    }
}

impl tokio::io::AsyncRead for Transport {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Transport::Plain(s) => std::pin::Pin::new(s).poll_read(cx, buf),
            Transport::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl tokio::io::AsyncWrite for Transport {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Transport::Plain(s) => std::pin::Pin::new(s).poll_write(cx, buf),
            Transport::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Transport::Plain(s) => std::pin::Pin::new(s).poll_flush(cx),
            Transport::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Transport::Plain(s) => std::pin::Pin::new(s).poll_shutdown(cx),
            Transport::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// What a successful connection proved: the server logged us in and told us what INBOX holds.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ConnectionReport {
    pub messages: u32,
    pub uid_validity: Option<u32>,
    pub uid_next: Option<u32>,
    /// In the server's own words where it gave a sentence of its own; otherwise ours, naming
    /// exactly what was proved.
    pub answer: String,
}

/// Connect, log in and SELECT INBOX. Everything the "Test connection" button needs, and the first
/// half of every poll.
async fn connect(cfg: &ImapConfig) -> Result<(Session<Transport>, ConnectionReport), String> {
    let addr = format!("{}:{}", cfg.host, cfg.port);
    let tcp = tokio::time::timeout(IO_TIMEOUT, tokio::net::TcpStream::connect(&addr))
        .await
        .map_err(|_| format!("{addr} did not answer within 20 seconds"))?
        .map_err(|e| format!("could not connect to {addr}: {e}"))?;
    let _ = tcp.set_nodelay(true);

    let transport = if cfg.tls {
        let connector = tokio_native_tls::TlsConnector::from(
            native_tls::TlsConnector::builder()
                .build()
                .map_err(|e| format!("could not start TLS: {e}"))?,
        );
        let tls = tokio::time::timeout(IO_TIMEOUT, connector.connect(&cfg.host, tcp))
            .await
            .map_err(|_| format!("{addr} did not finish the TLS handshake within 20 seconds"))?
            .map_err(|e| format!("TLS to {addr} failed: {e}"))?;
        Transport::Tls(Box::new(tls))
    } else {
        Transport::Plain(tcp)
    };

    let client = async_imap::Client::new(transport);
    let mut session = tokio::time::timeout(IO_TIMEOUT, client.login(&cfg.username, &cfg.password))
        .await
        .map_err(|_| format!("{addr} did not answer the login within 20 seconds"))?
        // `login` hands back `(Error, Client)` on refusal; the client is the still-open connection,
        // which we drop here on purpose — a refused credential is not retried on this connection.
        .map_err(|(e, _client)| format!("the mail server refused the login: {e}"))?;

    let mailbox = tokio::time::timeout(IO_TIMEOUT, session.select("INBOX"))
        .await
        .map_err(|_| format!("{addr} did not answer SELECT INBOX within 20 seconds"))?
        .map_err(|e| format!("the server refused to open INBOX: {e}"))?;

    let answer = format!(
        "Signed in to {addr} as {} — INBOX holds {} message{}.",
        cfg.username,
        mailbox.exists,
        if mailbox.exists == 1 { "" } else { "s" }
    );
    Ok((
        session,
        ConnectionReport {
            messages: mailbox.exists,
            uid_validity: mailbox.uid_validity,
            uid_next: mailbox.uid_next,
            answer,
        },
    ))
}

/// The "Test connection" arm: connect, log in, SELECT INBOX, report counts or the server's own
/// refusal sentence. Never writes anything anywhere.
pub async fn test_connection(cfg: &ImapConfig) -> Result<ConnectionReport, String> {
    match connect(cfg).await {
        Ok((mut session, report)) => {
            let _ = tokio::time::timeout(IO_TIMEOUT, session.logout()).await;
            Ok(report)
        }
        Err(e) => Err(e),
    }
}

/// One message parsed out of an RFC822 body.
struct ParsedMail {
    from: String,
    to: String,
    from_name: Option<String>,
    subject: String,
    body_plain: String,
    body_html: Option<String>,
    message_id: Option<String>,
    in_reply_to: Option<String>,
    auto_generated: bool,
    automated_reason: Option<&'static str>,
    provider_spam: bool,
    files: Vec<InboundFile>,
    attachment_bytes: usize,
}

fn header_pairs(raw: &mail_parser::Message<'_>) -> Vec<(String, String)> {
    raw.headers_raw()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn part_filename(part: &mail_parser::MessagePart<'_>) -> Option<String> {
    for header in part.headers() {
        let name = header.name().to_ascii_lowercase();
        if name == "content-disposition" || name == "content-type" {
            if let Some(ct) = header.value().as_content_type() {
                if let Some(v) = ct.attribute("filename").or_else(|| ct.attribute("name")) {
                    let v = v.trim().to_string();
                    if !v.is_empty() {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

fn part_content_type(part: &mail_parser::MessagePart<'_>) -> String {
    for header in part.headers() {
        if header.name().eq_ignore_ascii_case("content-type") {
            if let Some(ct) = header.value().as_content_type() {
                let sub = ct.subtype().unwrap_or("octet-stream");
                return format!("{}/{}", ct.ctype(), sub);
            }
        }
    }
    "application/octet-stream".to_string()
}

fn part_content_id(part: &mail_parser::MessagePart<'_>) -> Option<String> {
    for header in part.headers() {
        if header.name().eq_ignore_ascii_case("content-id") {
            if let Some(v) = header.value().as_text() {
                return Some(v.trim().trim_matches(['<', '>']).to_string());
            }
        }
    }
    None
}

/// RFC822 bytes → everything the shared routing writer needs. A message that cannot be parsed is
/// an ERROR (the UID is not advanced, so the next pass retries) — never silently skipped, because
/// a skipped message with an advanced UID is mail the customer lost.
fn parse_mail(raw: &[u8]) -> Result<ParsedMail, String> {
    let Some(msg) = mail_parser::MessageParser::default().parse(raw) else {
        return Err("the message body could not be read as an email".to_string());
    };

    let from_addr = msg
        .from()
        .and_then(|a| a.first())
        .and_then(|a| a.address())
        .map(str::to_string)
        .unwrap_or_default();
    let from_name = msg
        .from()
        .and_then(|a| a.first())
        .and_then(|a| a.name())
        .map(str::to_string);
    let to_addr = msg
        .to()
        .and_then(|a| a.first())
        .and_then(|a| a.address())
        .map(str::to_string)
        .unwrap_or_default();

    let pairs = header_pairs(&msg);
    let auto_generated = super::providers::machine_generated_from_pairs(&pairs);
    // IMAP carries no provider spam verdict, but a mail server that runs its own filter writes
    // one of these. It is the provider's own call, so it takes the same arm a webhook provider's
    // spam flag takes (stored in Spam, no contact, no ticket).
    let provider_spam = pairs.iter().any(|(k, v)| {
        let k = k.to_ascii_lowercase();
        let v = v.to_ascii_lowercase();
        (k == "x-spam-flag" && v.trim() == "yes")
            || (k == "x-spam-status" && v.trim_start().starts_with("yes"))
    });

    let mut files: Vec<InboundFile> = Vec::new();
    let mut attachment_bytes = 0usize;
    for part in msg.attachments() {
        let bytes = part.contents().to_vec();
        let filename = part_filename(part).unwrap_or_else(|| {
            if part.is_text_html() {
                "message.html".to_string()
            } else {
                "attachment".to_string()
            }
        });
        attachment_bytes += bytes.len();
        files.push(InboundFile {
            filename,
            content_type: part_content_type(part),
            content_id: part_content_id(part),
            is_inline: false,
            bytes,
        });
    }

    let body_plain = msg.body_text(0).map(|c| c.into_owned()).unwrap_or_default();
    let body_html = msg.body_html(0).map(|c| c.into_owned());

    // A message with no From at all cannot be routed to a contact; it is still stored (the
    // contract is "mail is never dropped"), addressed as unknown.
    let from = if from_addr.trim().is_empty() {
        "unknown@unknown.invalid".to_string()
    } else {
        from_addr
    };
    // People vs Automated (kanban item 2, 2027-01-01): the same named, display-only verdict the
    // two webhook receivers compute, read off the same header pairs this path already parsed.
    let automated_reason = super::providers::automated_classification(&pairs, &from);

    Ok(ParsedMail {
        from,
        to: to_addr,
        from_name,
        subject: msg.subject().unwrap_or("").to_string(),
        body_plain,
        body_html,
        message_id: msg.message_id().map(str::to_string),
        in_reply_to: {
            let v = msg.in_reply_to().as_text().map(str::to_string);
            v.filter(|s| !s.trim().is_empty())
        },
        auto_generated,
        automated_reason,
        provider_spam,
        files,
        attachment_bytes,
    })
}

/// One box that is due a poll.
#[derive(Debug, sqlx::FromRow)]
struct PollBox {
    id: Uuid,
    tenant_id: Uuid,
    email_address: String,
    imap_host: Option<String>,
    imap_port: Option<i32>,
    imap_tls: bool,
    imap_username: Option<String>,
    imap_secret_encrypted: Option<String>,
    imap_uidvalidity: Option<i64>,
    imap_last_uid: Option<i64>,
}

/// The credentials of one box, or the plain sentence that says why they are unusable.
fn credentials_for(row: &PollBox) -> Result<ImapConfig, String> {
    let host = row
        .imap_host
        .clone()
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| "This mailbox has no IMAP server saved yet.".to_string())?;
    let username = row
        .imap_username
        .clone()
        .filter(|u| !u.trim().is_empty())
        .ok_or_else(|| "This mailbox has no IMAP username saved yet.".to_string())?;
    let sealed = row
        .imap_secret_encrypted
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "This mailbox has no IMAP password saved yet.".to_string())?;
    // Tolerant reader: opens with the current master key, the previous one during a rotation
    // window, then the built-in legacy key — a rotated secret must not strand an IMAP password.
    let password = encryption::decrypt_api_key_tolerant(row.tenant_id, &sealed)
        .map_err(|_| "The saved IMAP password could not be opened. Save it again.".to_string())?;
    let port = row
        .imap_port
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .unwrap_or(if row.imap_tls { 993 } else { 143 });
    Ok(ImapConfig {
        host,
        port,
        tls: row.imap_tls,
        username,
        password,
    })
}

/// Ingest what one open session has that is newer than `last_uid`.
///
/// Returns the highest UID safely stored. It advances only after the shared routing writer has
/// answered OK for that message, so a crash between the two re-reads the message on the next pass
/// and `private_email_messages`' unique (tenant_id, message_id) index makes that a no-op — never a
/// second ticket and never a second auto-reply.
async fn ingest_new(
    state: &AppState,
    row: &PollBox,
    session: &mut Session<Transport>,
    last_uid: i64,
) -> Result<(i64, usize), String> {
    let set = format!("{}:*", last_uid.max(0) + 1);
    let mut fetch = session
        .uid_fetch(&set, "(UID RFC822.SIZE BODY.PEEK[])")
        .await
        .map_err(|e| format!("the server refused the fetch: {e}"))?;

    let mut highest = last_uid;
    let mut stored = 0usize;
    let mut seen = 0i64;
    while let Some(item) = tokio::time::timeout(IO_TIMEOUT, fetch.next())
        .await
        .map_err(|_| "the server stopped answering during the fetch".to_string())?
    {
        let item = item.map_err(|e| format!("the server dropped the connection: {e}"))?;
        let Some(uid) = item.uid else { continue };
        let uid = i64::from(uid);
        // `UID n:*` returns the LAST message even when nothing is newer than n. The filter is
        // what makes a quiet mailbox cost zero writes.
        if uid <= last_uid {
            continue;
        }
        seen += 1;
        if seen > BATCH_LIMIT {
            // The next tick continues from the highest stored UID.
            break;
        }
        let body = item
            .body()
            .ok_or_else(|| format!("message {uid} arrived without a body"))?
            .to_vec();

        let parsed = parse_mail(&body)?;
        let delivery = Delivery {
            tenant_id: row.tenant_id,
            mailbox_id: Some(row.id),
            recipient: row.email_address.clone(),
            inbound: InboundEmail {
                from: parsed.from,
                to: if parsed.to.trim().is_empty() {
                    row.email_address.clone()
                } else {
                    parsed.to
                },
                subject: parsed.subject,
                body_plain: parsed.body_plain,
                body_html: parsed.body_html,
                message_id: parsed.message_id,
                in_reply_to: parsed.in_reply_to,
                provider_message_id: Some(uid.to_string()),
                is_auto_generated: parsed.auto_generated,
                automated_reason: parsed.automated_reason,
            },
            is_spam: parsed.provider_spam,
            has_attachments: !parsed.files.is_empty(),
            attachment_bytes: parsed.attachment_bytes,
            files: parsed.files,
            provider: "imap",
            from_display_name: parsed.from_name,
        };

        // THE ONE ROUTING WRITER — identical to what both webhook receivers call.
        let answer = ingest_inbound(state, delivery)
            .await
            .map_err(|e| format!("message {uid} could not be stored: {e}"))?;
        let newly_stored = answer
            .0
            .get("stored")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if !newly_stored {
            tracing::info!(
                mailbox = %row.email_address,
                uid,
                "imap: this message was already stored (Message-ID dedupe); the cursor advances"
            );
        }

        highest = uid;
        if newly_stored {
            stored += 1;
        }
    }
    Ok((highest, stored))
}

/// Poll every mailbox that is due. Called from the existing 60-second worker tick.
pub async fn poll_all(state: &AppState) {
    let due = sqlx::query_as::<_, PollBox>(
        r#"
        SELECT id, tenant_id, email_address, imap_host, imap_port, imap_tls,
               imap_username, imap_secret_encrypted, imap_uidvalidity, imap_last_uid
        FROM private_email_boxes
        WHERE inbound_mode = 'imap' AND status = 'active'
          AND imap_host IS NOT NULL
          AND (imap_last_polled_at IS NULL
               OR imap_last_polled_at < now() - make_interval(secs => $1))
          AND (imap_last_error IS NULL
               OR imap_last_polled_at IS NULL
               OR imap_last_polled_at < now() - make_interval(secs => $2))
        ORDER BY imap_last_polled_at NULLS FIRST
        LIMIT 25
        "#,
    )
    .bind(POLL_GAP_SECS as f64)
    .bind(ERROR_BACKOFF_SECS as f64)
    .fetch_all(&state.db)
    .await;

    let boxes = match due {
        Ok(b) => b,
        Err(e) => {
            tracing::error!(error = %e, "imap poller: could not read the due mailboxes");
            return;
        }
    };

    for row in boxes {
        let result = poll_one(state, &row).await;
        let (error, stored) = match result {
            Ok(stored) => (None, stored),
            Err(sentence) => {
                tracing::warn!(
                    tenant = %row.tenant_id,
                    mailbox = %row.email_address,
                    error = %sentence,
                    "imap poll failed; the mailbox waits before the next attempt"
                );
                (Some(sentence), 0)
            }
        };
        if let Err(e) = sqlx::query(
            r#"
            UPDATE private_email_boxes
               SET imap_last_polled_at = now(),
                   imap_last_error = $3,
                   updated_at = updated_at
             WHERE id = $1 AND tenant_id = $2
            "#,
        )
        .bind(row.id)
        .bind(row.tenant_id)
        .bind(&error)
        .execute(&state.db)
        .await
        {
            tracing::error!(error = %e, mailbox = %row.email_address, "imap poller: could not record the poll");
            continue;
        }
        if stored > 0 {
            tracing::info!(
                tenant = %row.tenant_id,
                mailbox = %row.email_address,
                stored,
                "imap poll: new mail stored in the shared inbox"
            );
        }
    }
}

/// One mailbox: connect, drain what is new, advance the cursor, close.
async fn poll_one(state: &AppState, row: &PollBox) -> Result<usize, String> {
    let cfg = credentials_for(row)?;
    let (mut session, mailbox) = connect(&cfg).await?;

    // A changed UIDVALIDITY means the server renumbered the mailbox: every stored UID is
    // meaningless, so the cursor restarts at zero and the Message-ID unique index absorbs
    // whatever was already stored.
    let mut last_uid = row.imap_last_uid.unwrap_or(0);
    if let (Some(stored), Some(now)) = (row.imap_uidvalidity, mailbox.uid_validity) {
        if stored != i64::from(now) {
            last_uid = 0;
            tracing::info!(
                mailbox = %row.email_address,
                "imap: UIDVALIDITY changed; restarting the cursor and relying on Message-ID dedupe"
            );
        }
    }

    let (highest, stored) = ingest_new(state, row, &mut session, last_uid).await?;

    // The cursor and the UIDVALIDITY are recorded AFTER the messages are stored. A crash between
    // the two re-reads them next pass; the dedupe index makes that harmless. Advancing first
    // would risk losing mail, which is the one unacceptable outcome.
    sqlx::query(
        r#"
        UPDATE private_email_boxes
           SET imap_last_uid = $3,
               imap_uidvalidity = COALESCE($4, imap_uidvalidity),
               updated_at = now()
         WHERE id = $1 AND tenant_id = $2
        "#,
    )
    .bind(row.id)
    .bind(row.tenant_id)
    .bind(highest)
    .bind(mailbox.uid_validity.map(i64::from))
    .execute(&state.db)
    .await
    .map_err(|e| format!("the message was stored but the cursor could not be saved: {e}"))?;

    let _ = tokio::time::timeout(IO_TIMEOUT, session.logout()).await;
    Ok(stored)
}

/// Encrypt a password for storage, failing closed when the master secret is not configured.
pub fn seal_password(tenant_id: Uuid, password: &str) -> Result<String, AppError> {
    encryption::encrypt_api_key(tenant_id, password).map_err(|e| {
        AppError::Validation(format!(
            "This deployment cannot store the password safely right now ({e})."
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIMPLE: &str = "From: Ada Lovelace <ada@analytical.example>\r\n\
To: support@example.test\r\n\
Subject: =?utf-8?q?Hello_from_the_engine?=\r\n\
Message-Id: <abc123@analytical.example>\r\n\
In-Reply-To: <parent@analytical.example>\r\n\
Date: Mon, 1 Dec 2026 10:00:00 -0500\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
The engine computes Bernoulli numbers.\r\n";

    #[test]
    fn a_plain_message_keeps_its_identity_and_body() {
        let parsed = parse_mail(SIMPLE.as_bytes()).expect("a plain RFC822 message must parse");
        assert_eq!(parsed.from, "ada@analytical.example");
        assert_eq!(parsed.from_name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(parsed.subject, "Hello from the engine");
        assert_eq!(
            parsed.message_id.as_deref(),
            Some("abc123@analytical.example")
        );
        assert_eq!(
            parsed.in_reply_to.as_deref(),
            Some("parent@analytical.example")
        );
        assert!(parsed.body_plain.contains("Bernoulli numbers"));
        assert!(!parsed.auto_generated);
        assert!(!parsed.provider_spam);
        assert!(parsed.files.is_empty());
    }

    #[test]
    fn a_machine_notice_is_flagged_so_no_auto_reply_answers_it() {
        let raw = SIMPLE.replace(
            "Date: Mon, 1 Dec 2026 10:00:00 -0500\r\n",
            "Date: Mon, 1 Dec 2026 10:00:00 -0500\r\nAuto-Submitted: auto-replied\r\n",
        );
        let parsed = parse_mail(raw.as_bytes()).expect("a machine notice must still parse");
        assert!(
            parsed.auto_generated,
            "Auto-Submitted other than `no` means a machine wrote it"
        );
        assert_eq!(parsed.automated_reason, Some("auto-submitted"));
    }

    #[test]
    fn an_ordinary_sender_carries_no_automated_reason() {
        let parsed = parse_mail(SIMPLE.as_bytes()).expect("a plain RFC822 message must parse");
        assert_eq!(parsed.automated_reason, None);
    }

    #[test]
    fn a_servers_own_spam_verdict_files_the_message_as_spam() {
        let raw = SIMPLE.replace(
            "Date: Mon, 1 Dec 2026 10:00:00 -0500\r\n",
            "Date: Mon, 1 Dec 2026 10:00:00 -0500\r\nX-Spam-Flag: YES\r\n",
        );
        let parsed = parse_mail(raw.as_bytes()).expect("a spam-flagged message must still parse");
        assert!(parsed.provider_spam);
    }

    #[test]
    fn an_attachment_part_travels_with_its_name_type_and_bytes() {
        let raw = "\
From: Ada <ada@analytical.example>\r\n\
To: support@example.test\r\n\
Subject: report\r\n\
Message-Id: <with-attachment@analytical.example>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"BOUND\"\r\n\
\r\n\
--BOUND\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
See attached.\r\n\
--BOUND\r\n\
Content-Type: application/pdf; name=\"report.pdf\"\r\n\
Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQK\r\n\
--BOUND--\r\n";
        let parsed = parse_mail(raw.as_bytes()).expect("a multipart message must parse");
        assert_eq!(parsed.files.len(), 1, "exactly one file part");
        assert_eq!(parsed.files[0].filename, "report.pdf");
        assert_eq!(parsed.files[0].content_type, "application/pdf");
        assert_eq!(parsed.files[0].bytes, b"%PDF-1.4\n");
        assert_eq!(parsed.attachment_bytes, b"%PDF-1.4\n".len());
        assert!(parsed.body_plain.contains("See attached"));
    }

    #[test]
    fn a_message_with_no_from_is_still_stored_and_addressed_as_unknown() {
        let raw = "Subject: no sender\r\nMessage-Id: <nosender@example.test>\r\n\r\nbody\r\n";
        let parsed = parse_mail(raw.as_bytes()).expect("a From-less message must still parse");
        assert_eq!(parsed.from, "unknown@unknown.invalid");
    }
}
