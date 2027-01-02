//! Email provider abstraction — Mailgun, SMTP, SendGrid (inbound), SES, Postmark.
//!
//! Each provider implements the `EmailProvider` trait for SENDING. The send layer calls the trait,
//! never a specific provider.
//!
//! ## Sending and receiving are TWO choices (kanban t_04db9228)
//! `provider_type` answers how a domain SENDS (`mailgun` over its API, `smtp` for Amazon SES /
//! SendGrid / Postmark / Google Workspace / any SMTP server). `inbound_provider` answers how it
//! RECEIVES (`mailgun` or `sendgrid` — the two receivers that exist — or `none`). They are
//! independent on purpose, so a customer never has to move their outbound mail in order to receive
//! with us.
//!
//! ## Inbound model
//! - **Push (webhook)**: the provider POSTs to one of our receivers. `mailgun` signs the delivery
//!   (HMAC-SHA256 over timestamp+token, per-domain signing key). `sendgrid` signs nothing — its
//!   Inbound Parse has no signature mechanism at all — so the per-domain token in the URL path is
//!   the credential (`providers::sendgrid`).

/// A file that travels WITH the message as a real MIME part (kanban t_f919924f). Defined beside the
/// storage model (`attachments`) and re-exported here so a provider does not depend on the database.
pub use super::attachments::OutgoingAttachment;

pub mod mailgun;
pub mod sendgrid;
pub mod smtp;

use async_trait::async_trait;
use uuid::Uuid;

/// Result of a send attempt.
#[derive(Debug)]
pub struct SendResult {
    pub success: bool,
    pub provider_message_id: Option<String>,
    pub error: Option<String>,
    /// The provider's own HTTP status on a refusal (Mailgun answers 401/403/400 when the credential
    /// is not authorized to send from the From domain). `None` for a transport/config failure, or
    /// for a provider (SMTP) that has no HTTP status to report (kanban t_173142cf).
    pub provider_status: Option<u16>,
}

/// Parsed inbound email from any provider's webhook.
#[derive(Debug, Clone)]
pub struct InboundEmail {
    pub from: String,
    pub to: String,
    pub subject: String,
    pub body_plain: String,
    pub body_html: Option<String>,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub provider_message_id: Option<String>,
    /// True when the message announces itself as machine-generated (`Auto-Submitted`,
    /// `X-Autoreply`, `Precedence: bulk`, a delivery-status report, a mailing list). The
    /// auto-reply engine must never answer one of these: two auto-responders pointing at each
    /// other is a mail loop, and a reply to a bounce report goes to a null sender.
    pub is_auto_generated: bool,
    /// People vs Automated (kanban item 2, 2027-01-01): which named signal, if any, says this
    /// delivery is automated rather than a person writing in. `None` for an ordinary human
    /// message. Stored verbatim on the message row and returned in the list/detail payloads —
    /// it is a DISPLAY label only and never changes what `is_auto_generated` above decides.
    pub automated_reason: Option<&'static str>,
}

/// Headers that say "a machine wrote this, not a person" (`RFC 3834` and the older de-facto set).
///
/// The list is deliberately conservative: every entry here stops an automatic reply, so a header
/// that legitimately appears on human mail would silently kill the feature for that sender.
pub(crate) fn machine_generated_from_pairs(pairs: &[(String, String)]) -> bool {
    pairs.iter().any(|(k, v)| {
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim().to_ascii_lowercase();
        match k.as_str() {
            // RFC 3834: any value other than `no` means the sender is an automatic responder.
            "auto-submitted" => v != "no",
            "x-autoreply" | "x-autorespond" | "x-auto-reply" => true,
            "precedence" => matches!(v.as_str(), "bulk" | "auto_reply" | "junk" | "list"),
            "list-id" | "list-post" | "list-unsubscribe" => true,
            // A delivery-status report (a bounce) has a null sender and no human behind it.
            "content-type" => v.starts_with("multipart/report"),
            _ => false,
        }
    })
}

/// A raw header block (SendGrid posts the whole thing as one form field) into `(name, value)`
/// pairs, honouring RFC 5322 folded continuation lines (a header value wrapped onto the next line
/// with leading whitespace).
fn parse_header_block(block: &str) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for line in block.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = pairs.last_mut() {
                last.1.push(' ');
                last.1.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            pairs.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    pairs
}

/// The same verdict from a raw header block (SendGrid posts the whole block as one form field).
pub(crate) fn machine_generated_from_block(block: &str) -> bool {
    machine_generated_from_pairs(&parse_header_block(block))
}

/// Mailgun forwards the header block as `message-headers`, a JSON array of [name, value] pairs.
pub(crate) fn machine_generated_from_json(raw: &str) -> bool {
    match serde_json::from_str::<Vec<(String, String)>>(raw) {
        Ok(pairs) => machine_generated_from_pairs(&pairs),
        Err(_) => false,
    }
}

/// People vs Automated (kanban item 2, 2027-01-01) — a DISPLAY verdict only, read once at inbound
/// storage time and never consulted by the auto-reply brake above or by anything that sends,
/// routes or notifies. Deliberately a SMALLER, named set than `machine_generated_from_pairs`
/// (which errs broad because every entry there silences the auto-reply engine): a mis-fire here
/// only mislabels a row in a filter, so it sticks to the handful of signals a mail provider
/// genuinely uses to say "this is bulk/automatic mail" rather than every conservative heuristic
/// that brake uses.
///
/// Returns the short, stable reason slug that fired, or `None` for an ordinary human message.
pub(crate) fn automated_classification(
    pairs: &[(String, String)],
    from_address: &str,
) -> Option<&'static str> {
    for (k, v) in pairs {
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        match k.as_str() {
            "list-unsubscribe" | "list-unsubscribe-post" => return Some("list-unsubscribe"),
            "precedence" if matches!(v.to_ascii_lowercase().as_str(), "bulk" | "list" | "junk") => {
                return Some("precedence")
            }
            // RFC 3834: any value other than "no" means an automatic responder wrote this.
            "auto-submitted" if !v.is_empty() && !v.eq_ignore_ascii_case("no") => {
                return Some("auto-submitted")
            }
            "x-auto-response-suppress" if !v.is_empty() => return Some("auto-response-suppress"),
            _ => {}
        }
    }
    let local = from_address
        .split('@')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if matches!(
        local.as_str(),
        "noreply"
            | "no-reply"
            | "donotreply"
            | "do-not-reply"
            | "postmaster"
            | "mailer-daemon"
            | "bounce"
            | "bounces"
    ) {
        return Some("no-reply-address");
    }
    None
}

/// The same verdict from a raw header block (SendGrid posts the whole block as one form field).
pub(crate) fn automated_classification_from_block(
    block: &str,
    from_address: &str,
) -> Option<&'static str> {
    automated_classification(&parse_header_block(block), from_address)
}

/// Mailgun forwards the header block as `message-headers`, a JSON array of [name, value] pairs.
pub(crate) fn automated_classification_from_json(
    raw: &str,
    from_address: &str,
) -> Option<&'static str> {
    match serde_json::from_str::<Vec<(String, String)>>(raw) {
        Ok(pairs) => automated_classification(&pairs, from_address),
        Err(_) => None,
    }
}

/// Configuration for a domain's email provider, loaded from the database.
#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub tenant_id: Uuid,
    pub domain_id: Uuid,
    pub domain: String,
    pub provider_type: String, // "mailgun", "smtp", "ses", "postmark"
    pub encrypted_api_key: Option<String>,
    pub region: Option<String>,
    // SMTP-specific
    pub smtp_host: Option<String>,
    pub smtp_port: Option<i32>,
    pub smtp_username: Option<String>,
    pub encrypted_smtp_password: Option<String>,
    pub smtp_tls: bool,
    // Inbound
    pub inbound_mode: String,
    pub encrypted_webhook_key: Option<String>,
    /// HOW THIS DOMAIN RECEIVES: `mailgun` | `sendgrid` | `none` (kanban t_04db9228). The receiver
    /// a delivery must be authenticated by, independent of how the domain SENDS.
    pub inbound_provider: String,
}

impl ProviderConfig {
    /// The receiver that answers for this domain, or `None` for a sending-only domain.
    ///
    /// `Some("mailgun")` / `Some("sendgrid")` name real receivers in this binary; `none` (and any
    /// value a hand-edited row could carry) means no delivery can be authenticated for it, so both
    /// receivers refuse rather than one of them silently accepting.
    pub fn receiver(&self) -> Option<&'static str> {
        match self.inbound_provider.trim().to_ascii_lowercase().as_str() {
            "mailgun" => Some("mailgun"),
            "sendgrid" => Some("sendgrid"),
            _ => None,
        }
    }
}

/// One image that belongs INSIDE the message body (kanban t_b671a0f7).
///
/// The company logo travels with the message instead of being fetched from a URL: the HTML points at
/// `cid:<content_id>` and this part carries the bytes. That is what makes "deleting or updating the
/// logo never breaks already-sent mail" true — a mailbox holding last month's message still draws
/// last month's bytes — and it renders even where remote images are blocked until the reader allows
/// them. `content_id` is also the part's FILENAME because Mailgun derives the Content-ID it publishes
/// from the filename, so both providers resolve the same `cid:` reference.
#[derive(Debug, Clone)]
pub struct InlineImage {
    pub content_id: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// The unified email provider trait. All providers implement this.
#[async_trait]
#[async_trait::async_trait]
pub trait EmailProvider: Send + Sync {
    /// Human-readable name for logging/debugging.
    fn name(&self) -> &'static str;

    /// Send an outbound email. Returns result with optional provider message ID.
    ///
    /// `cc` and `bcc` are separate from `to` on purpose: folding a blind copy into the visible
    /// recipient list would publish the very addresses the sender hid. Both are honoured by every
    /// provider this app ships (Mailgun's own `cc`/`bcc` fields, lettre's `.cc()`/`.bcc()`).
    ///
    /// `body_text` is the plain-text alternative. It is not optional decoration: a message with only
    /// an `html` part scores worse with spam filters and is unreadable in a text-only client, and the
    /// old code passed the typed plain text AS the html part.
    #[allow(clippy::too_many_arguments)]
    async fn send(
        &self,
        config: &ProviderConfig,
        from: &str,
        to: &str,
        cc: &[String],
        bcc: &[String],
        subject: &str,
        body_text: &str,
        body_html: &str,
        inline: Option<&InlineImage>,
        attachments: &[OutgoingAttachment],
        in_reply_to: Option<&str>,
        // OPT-OUT HEADERS: the signed one-click unsubscribe URL when this send is opt-out class. Each
        // provider puts it in its own `List-Unsubscribe` + `List-Unsubscribe-Post` headers, which is what
        // lets Gmail and Yahoo draw their own unsubscribe button. Campaign mail has carried these since the
        // gate shipped; inbox mail did not, because its send path bypassed the gate (fixed 2026-11-25).
        unsubscribe_url: Option<&str>,
    ) -> SendResult;

    /// Validate and parse an inbound webhook payload into a normalized InboundEmail.
    /// Returns None if signature validation fails or the payload isn't a valid inbound message.
    fn accept_inbound(&self, config: &ProviderConfig, body: &[u8]) -> Option<InboundEmail>;

    /// Parse a delivery authenticated by something other than this provider's signature. Defaults to
    /// refusing: only a provider that has a documented second credential may answer.
    fn parse_unverified(&self, _body: &[u8]) -> Option<InboundEmail> {
        None
    }
}

/// Build the correct provider from a config.
pub fn provider_for(config: &ProviderConfig) -> Box<dyn EmailProvider> {
    match config.provider_type.as_str() {
        "smtp" => Box::new(smtp::SmtpProvider),
        _ => Box::new(mailgun::MailgunProvider),
    }
}

/// The parser that answers a delivery on the MAILGUN receiver route.
///
/// Receiving is its OWN choice (kanban t_04db9228), so this must never be [`provider_for`]: that
/// picks by `provider_type`, which is how the domain SENDS. A customer who keeps Amazon SES (or any
/// SMTP service) for outbound and lets Mailgun deliver inbound — the combination the receiving
/// selector exists for — was handed the SMTP provider here, whose `accept_inbound` always answers
/// `None`; every delivery was refused and the log blamed the signing key for a key that was fine.
/// Measured live on ADASwift 2026-11-12 and ported fleet-wide (kanban t_5f71b8ff).
pub fn inbound_provider_for(_config: &ProviderConfig) -> Box<dyn EmailProvider> {
    // This route IS Mailgun's receiver: every domain that reaches it was checked by the handler
    // (`receiver()` must answer "mailgun"), and a SendGrid domain is refused with a sentence that
    // names its own door. So the parser is Mailgun's, whatever the domain uses to SEND.
    Box::new(mailgun::MailgunProvider)
}

#[cfg(test)]
mod automated_classification_tests {
    use super::automated_classification;

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn an_ordinary_human_message_is_not_automated() {
        assert_eq!(
            automated_classification(&pairs(&[("Subject", "Hi")]), "person@example.com"),
            None
        );
    }

    #[test]
    fn list_unsubscribe_is_automated() {
        assert_eq!(
            automated_classification(
                &pairs(&[("List-Unsubscribe", "<mailto:off@example.com>")]),
                "newsletter@example.com"
            ),
            Some("list-unsubscribe")
        );
    }

    #[test]
    fn list_unsubscribe_post_is_automated() {
        assert_eq!(
            automated_classification(
                &pairs(&[("List-Unsubscribe-Post", "List-Unsubscribe=One-Click")]),
                "newsletter@example.com"
            ),
            Some("list-unsubscribe")
        );
    }

    #[test]
    fn bulk_precedence_is_automated_but_first_class_mail_is_not() {
        assert_eq!(
            automated_classification(&pairs(&[("Precedence", "bulk")]), "a@example.com"),
            Some("precedence")
        );
        assert_eq!(
            automated_classification(&pairs(&[("Precedence", "list")]), "a@example.com"),
            Some("precedence")
        );
        assert_eq!(
            automated_classification(&pairs(&[("Precedence", "junk")]), "a@example.com"),
            Some("precedence")
        );
        assert_eq!(
            automated_classification(&pairs(&[("Precedence", "first-class")]), "a@example.com"),
            None
        );
    }

    #[test]
    fn auto_submitted_anything_but_no_is_automated() {
        assert_eq!(
            automated_classification(&pairs(&[("Auto-Submitted", "auto-replied")]), "a@x.com"),
            Some("auto-submitted")
        );
        assert_eq!(
            automated_classification(&pairs(&[("Auto-Submitted", "no")]), "a@x.com"),
            None
        );
    }

    #[test]
    fn x_auto_response_suppress_is_automated() {
        assert_eq!(
            automated_classification(
                &pairs(&[("X-Auto-Response-Suppress", "All")]),
                "a@example.com"
            ),
            Some("auto-response-suppress")
        );
    }

    #[test]
    fn a_no_reply_local_part_is_automated_even_with_no_headers_at_all() {
        for local in [
            "noreply",
            "no-reply",
            "donotreply",
            "do-not-reply",
            "postmaster",
            "mailer-daemon",
            "bounce",
            "bounces",
        ] {
            assert_eq!(
                automated_classification(&[], &format!("{local}@example.com")),
                Some("no-reply-address"),
                "local part {local} should be classified automated"
            );
        }
    }

    #[test]
    fn headers_win_over_an_ordinary_local_part() {
        // The reason reported is whichever signal fired first; both are true here, and the
        // header is checked first by construction.
        assert_eq!(
            automated_classification(&pairs(&[("Precedence", "bulk")]), "person@example.com"),
            Some("precedence")
        );
    }
}
