//! Communication delivery providers — Mailgun, SMTP.com, Telnyx.
//!
//! Each provider implements a `deliver` function called by the dispatcher.
//!
//! ## Which transport an email actually goes out on (t_193e2259)
//!
//! Delivery is LAYERED, in this order:
//!   1. **Tenant BYOK** — `tenants.settings->'communications'` holds BOTH a `mailgun_domain` and a
//!      `mailgun_api_key`. The tenant's own domain and From identity are used.
//!   2. **Private Email BYOK** (t_d9d6120a) — a `private_email_domains` row the Private Email tab
//!      wrote: `provider_type = 'mailgun' AND verified AND mailgun_api_key <> ''`. Same effect as
//!      (1); it exists because a workspace that adds its domain in that tab holds its entire
//!      sending identity in a store this path never read, so its mail silently left on the
//!      platform transport (or, before t_193e2259, did not leave at all).
//!   3. **Platform transport** — the app's own `EMAIL_API_URL` / `EMAIL_API_KEY` / `EMAIL_FROM`
//!      (verified Mailgun domain). Used by every workspace that has not configured its own
//!      provider, which before this change was *every* workspace that had ever queued a mail
//!      (322 of 322): the platform settings existed in the environment but no code path read them,
//!      so the only outcome was a permanently `failed` row reading "Mailgun domain not configured".
//!   4. **Nothing** → a PERMANENT failure naming what is missing. Never a silent queue-and-forget.
//!
//! On the platform transport the `From` comes from `EMAIL_FROM` (it must be an address on the
//! DKIM-signing domain) and the tenant's own `from_email` becomes `h:Reply-To`, so replies still
//! reach the workspace without spoofing a domain the platform cannot sign for.
//!
//! Both BYOK stores are gated the same way and for the same reason: a half-configured identity (a
//! domain without a key, or a key this deployment cannot open) is NOT an identity — it falls
//! through to the platform transport, because a password reset must go out either way.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// Is outbound mail paused for this whole deployment?
///
/// Read on EVERY send (not cached at boot) so the switch takes effect without a restart of anything but
/// the process's environment — and so a pause can be lifted the moment the owner says so.
pub fn mail_sending_paused() -> bool {
    matches!(
        std::env::var("EMAIL_SENDING_PAUSED")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Where a delivery attempt's transport came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportSource {
    /// The workspace's own provider credentials (BYOK).
    Tenant,
    /// The platform's own mail settings (`EMAIL_*`).
    Platform,
    /// Neither is configured — a delivery attempt cannot even be made.
    None,
}

impl TransportSource {
    pub fn as_str(self) -> &'static str {
        match self {
            TransportSource::Tenant => "tenant",
            TransportSource::Platform => "platform",
            TransportSource::None => "none",
        }
    }
}

/// The platform's own mail transport, read from the environment.
#[derive(Debug, Clone)]
pub struct PlatformMail {
    /// Full Mailgun "send message" endpoint, e.g. https://api.mailgun.net/v3/<domain>/messages
    pub url: String,
    pub api_key: String,
    /// Must be an address on the domain `url` sends through, or receivers will DMARC-fail it.
    pub from: String,
}

/// Which store a workspace's own sending identity was read from. Kept explicit so a log line or the
/// API surface can say "your Private Email domain carried this", not just "tenant".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByokSource {
    /// `tenants.settings->'communications'` — the explicit provider choice.
    Settings,
    /// `private_email_domains` — the Private Email tab's own verified domain (t_d9d6120a).
    PrivateEmail,
    /// The account's automation lane — `mg.<main-domain>` (kanban t_044d5d62). Automation mail
    /// (auto-responders, sequences, campaigns, the send_email rule action) never shares the
    /// main-domain identity that warm human replies leave from.
    Automation,
}

impl ByokSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ByokSource::Settings => "settings",
            ByokSource::PrivateEmail => "private_email_domains",
            ByokSource::Automation => "automation",
        }
    }
}

/// A sending identity the workspace itself owns. Both halves are required: a domain without a key
/// (or the reverse) is not an identity, and neither is a key this deployment cannot open.
#[derive(Debug, Clone)]
pub struct ByokMailgun {
    pub domain: String,
    pub api_key: String,
    /// The workspace's own From, when its settings name one.
    pub from: Option<String>,
    /// Mailgun region of the domain: `"us"` (default) or `"eu"`.
    pub region: Option<String>,
    /// Which store this identity came from.
    pub source: ByokSource,
}

/// The non-secret half of a resolved identity, for the API/UI. Deliberately a different type so a
/// credential can never be serialised into the transport payload by accident.
#[derive(Debug, Clone)]
pub struct ByokDisplay {
    pub domain: String,
    pub from: Option<String>,
    pub source: ByokSource,
}

impl ByokMailgun {
    /// Build a candidate from a store, or `None` when either half is missing or blank.
    pub fn new(
        domain: Option<String>,
        api_key: Option<String>,
        from: Option<String>,
        region: Option<String>,
        source: ByokSource,
    ) -> Option<Self> {
        let clean = |v: Option<String>| -> Option<String> {
            v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        };
        Some(Self {
            domain: clean(domain)?,
            api_key: clean(api_key)?,
            from: clean(from),
            region: clean(region),
            source,
        })
    }

    /// Mailgun's send endpoint for THIS identity (region-aware).
    pub fn endpoint(&self) -> String {
        mailgun_endpoint(&self.domain, self.region.as_deref())
    }

    pub fn display(&self) -> ByokDisplay {
        ByokDisplay {
            domain: self.domain.clone(),
            from: self.from.clone(),
            source: self.source,
        }
    }
}

/// Mailgun's send endpoint for a domain in a region. `eu` is the only split region; everything
/// else (including no region at all) is the US endpoint, which is what the platform env uses.
pub fn mailgun_endpoint(domain: &str, region: Option<&str>) -> String {
    let base = match region.map(|r| r.trim().to_ascii_lowercase()).as_deref() {
        Some("eu") => "https://api.eu.mailgun.net",
        _ => "https://api.mailgun.net",
    };
    format!("{}/v3/{}/messages", base, domain)
}

/// Pick the workspace's own sending identity, in the order the product promises: the explicit
/// provider settings first (unchanged from t_193e2259), then a verified domain the workspace added
/// in the Private Email tab.
pub fn pick_byok(
    settings: Option<ByokMailgun>,
    private_email: Option<ByokMailgun>,
) -> Option<ByokMailgun> {
    settings.or(private_email)
}

/// How long a paused deployment parks a queued message before the worker looks at it again.
///
/// The worker re-defers on every tick, so this is a poll interval, not a deadline: nothing is lost
/// however long the pause lasts. Thirty minutes is short enough that a spot pause lifted at 09:00
/// resumes by 09:30 and long enough to keep a week-long stop from rewriting the queue every minute.
pub const PAUSE_DEFER_MINUTES: i64 = 30;

/// Result of ONE delivery attempt.
///
/// `permanent` is the difference between "retrying cannot help" (missing/bad credentials, a
/// domain the provider does not know, a malformed request) and "this failed, try again later"
/// (network error, 429, 5xx). Before t_193e2259 both looked identical in the database:
/// every row stayed `failed` with `retry_count = 0` for ever.
#[derive(Debug, Clone)]
pub struct DeliveryOutcome {
    pub ok: bool,
    pub error: Option<String>,
    pub permanent: bool,
    pub provider: Option<String>,
    /// The provider's own id for the accepted message (Mailgun: the `<id@domain>` it returns).
    pub provider_message_id: Option<String>,
    /// Refused BEFORE any provider traffic because the destination can never receive the message —
    /// a NANP fiction-block number (2026-11-22). Its own flag, because a `failed` row would blame a
    /// carrier that was never contacted.
    pub suppressed: bool,
    /// Refused because the WHOLE DEPLOYMENT's mailer is stopped (`EMAIL_SENDING_PAUSED`).
    ///
    /// Not a failure: nothing was attempted and nothing is wrong with the message or the address.
    /// [`record_attempt`] therefore puts the row back in the queue with a later `scheduled_at`
    /// rather than burning it as `failed`, so the mail resumes by itself the moment the pause is
    /// lifted and a customer's notification is never destroyed by an operator's safety stop.
    pub paused: bool,
}

impl DeliveryOutcome {
    pub fn sent(provider: &str, provider_message_id: Option<String>) -> Self {
        Self {
            ok: true,
            error: None,
            permanent: false,
            provider: Some(provider.to_string()),
            provider_message_id,
            suppressed: false,
            paused: false,
        }
    }

    /// A failure that retrying cannot fix.
    pub fn permanent(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(msg.into()),
            permanent: true,
            provider: None,
            provider_message_id: None,
            suppressed: false,
            paused: false,
        }
    }

    /// A failure worth another attempt.
    pub fn transient(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(msg.into()),
            permanent: false,
            provider: None,
            provider_message_id: None,
            suppressed: false,
            paused: false,
        }
    }

    /// Withheld before any provider traffic because the ADDRESS cannot exist at all — an RFC 2606 /
    /// 6761 reserved name (`example.invalid`, `.test`, `example.com`).
    ///
    /// Same row shape as [`Self::unreachable`]: permanent by nature and flagged so
    /// [`record_attempt`] stores `suppressed` rather than `failed`. A `failed` row would blame a mail
    /// provider that was never contacted, and would show up in the workspace's own communications log
    /// as a delivery failure for an address no mail client can ever own.
    pub fn cannot_exist(reason: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(reason.into()),
            permanent: true,
            provider: None,
            provider_message_id: None,
            suppressed: true,
            paused: false,
        }
    }

    /// Withheld before any provider traffic: the destination cannot receive the message.
    ///
    /// Permanent by nature (no retry can make a fiction-block number deliverable), and flagged so
    /// [`record_attempt`] stores `suppressed` rather than `failed`.
    pub fn unreachable(reason: &str) -> Self {
        Self {
            ok: false,
            error: Some(format!("undeliverable_number:{reason}")),
            permanent: true,
            provider: None,
            provider_message_id: None,
            suppressed: true,
            paused: false,
        }
    }

    /// Withheld before any provider traffic because the SMS consent gate said no — the number is
    /// on the local do-not-text list, or the shared consent layer returned `must_block` / was
    /// unreachable (kanban t_d9573c38). Stored as `suppressed` with the gate's own sentence.
    pub fn consent_blocked(reason: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(format!("consent_blocked: {}", reason.into())),
            permanent: true,
            provider: None,
            provider_message_id: None,
            suppressed: true,
            paused: false,
        }
    }

    /// Withheld because this deployment's mailer is STOPPED, not because anything is wrong.
    ///
    /// Unlike a permanent failure, nothing is lost: [`record_attempt`] leaves the row `queued` and
    /// pushes `scheduled_at` forward WITHOUT consuming `retry_count`, so the message waits out the
    /// pause and goes out by itself when the switch is turned back off (2026-11-26).
    pub fn paused_until_lifted(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(msg.into()),
            permanent: false,
            provider: None,
            provider_message_id: None,
            suppressed: false,
            paused: true,
        }
    }
}

/// The error text every un-deliverable email used to produce, kept verbatim so historical rows
/// and the new permanent failure are recognisably the same class.
pub const NOT_CONFIGURED_PREFIX: &str = "Email is not configured for this account";

/// A non-empty environment variable, trimmed.
fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The raw `EMAIL_*` trio that the platform transport used to be, as `(url, key, from)`.
///
/// Exposed so `platform_mail_config` can complete a PARTIALLY filled admin row field by field
/// (a rotated key with no endpoint of its own still rides on `EMAIL_API_URL`) — one reader of the
/// environment, so the fallback cannot drift from the transport.
pub fn platform_mail_env() -> (Option<String>, Option<String>, Option<String>) {
    (
        env_nonempty("EMAIL_API_URL"),
        env_nonempty("EMAIL_API_KEY"),
        env_nonempty("EMAIL_FROM"),
    )
}

/// The platform's own mail transport, read from the ENVIRONMENT only. `None` when it is incomplete
/// — and the missing variables are named at ERROR level (names only, never values) so an operator
/// sees a misconfiguration instead of a pile of failed rows.
///
/// This is the FALLBACK half: the delivery path resolves `platform_mail_config::resolved(db)`,
/// which prefers the admin-editable row. Kept public and environment-only so the pure resolution
/// policy stays unit-testable without a database.
pub fn platform_mail() -> Option<PlatformMail> {
    let (url, key, from) = platform_mail_env();
    match (url, key, from) {
        (Some(url), Some(api_key), Some(from)) => Some(PlatformMail { url, api_key, from }),
        (url, key, from) => {
            tracing::error!(
                email_api_url = url.is_some(),
                email_api_key = key.is_some(),
                email_from = from.is_some(),
                "{}: the platform mail transport is incomplete (EMAIL_API_URL / EMAIL_API_KEY / EMAIL_FROM)",
                NOT_CONFIGURED_PREFIX
            );
            None
        }
    }
}

/// The platform From identity, for the surfaces that need to show it (never the key).
pub fn platform_from() -> Option<String> {
    env_nonempty("EMAIL_FROM")
}

/// The Mailgun domain inside a send endpoint (`https://api.mailgun.net/v3/<domain>/messages`).
/// Display only — one parser, so the transport status and the admin panel cannot name different
/// domains for the same URL.
pub fn domain_of(url: &str) -> Option<String> {
    url.split("/v3/")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .map(|d| d.to_string())
        .filter(|d| !d.is_empty())
}

/// Can a delivery attempt be made at all, and on which transport? Used by the UI/API surface so
/// "email is not configured" is visible *before* somebody wonders why nothing arrived.
///
/// `byok` is the identity the DELIVERY path would resolve for this workspace (`pick_byok` of the
/// settings store and the Private Email store), so the surface cannot disagree with what actually
/// happens to a queued message. It is the display half only — no key can reach this function.
pub fn email_transport_status(byok: Option<&ByokDisplay>) -> Value {
    transport_status_from(byok, platform_mail())
}

/// The same answer with the platform transport resolved from the admin-editable row FIRST
/// (`platform_mail_config::resolved`), falling back to `EMAIL_*` — the order the delivery path
/// actually uses, so this surface cannot report "environment" while a saved credential carries the
/// message (kanban t_6a330ed2).
pub async fn email_transport_status_live(db: &PgPool, byok: Option<&ByokDisplay>) -> Value {
    transport_status_from(
        byok,
        super::platform_mail_config::resolved(db)
            .await
            .map(|t| t.mail()),
    )
}

fn transport_status_from(byok: Option<&ByokDisplay>, platform: Option<PlatformMail>) -> Value {
    let (source, domain, from, byok_source) = match byok {
        Some(b) => (
            TransportSource::Tenant,
            Some(b.domain.clone()),
            Some(
                b.from
                    .clone()
                    .unwrap_or_else(|| format!("noreply@{}", b.domain)),
            ),
            Some(b.source),
        ),
        None => match platform {
            Some(p) => {
                let domain = domain_of(&p.url);
                (TransportSource::Platform, domain, Some(p.from), None)
            }
            None => (TransportSource::None, None, None, None),
        },
    };
    json!({
        "source": source.as_str(),
        "configured": source != TransportSource::None,
        "domain": domain,
        "from": from,
        "byok_source": byok_source.map(|s| s.as_str()),
        "note": match source {
            TransportSource::Tenant => match byok_source {
                Some(ByokSource::PrivateEmail) =>
                    "using this account's verified domain from the Private Email tab",
                _ => "using this account's own provider credentials",
            },
            TransportSource::Platform => "using the platform mail transport (set a provider domain and key to send from your own domain)",
            TransportSource::None => "no email transport is configured for this account",
        }
    })
}

/// A delivery config carrying the PLATFORM transport, for the admin test-send.
///
/// `load_delivery_config` resolves the WORKSPACE's own BYOK first, so reusing it here would
/// sometimes test a different transport than the operator is looking at. This builds the config
/// from the platform credential explicitly; everything downstream is the same code the worker and
/// the workspace send path use, so the answer is the provider's real answer.
pub fn platform_test_config(
    tenant_id: Uuid,
    msg_id: Uuid,
    to: &str,
    subject: &str,
    body: &str,
    mail: &PlatformMail,
) -> DeliveryConfig {
    // The operator's own diagnostic test body is plain text; it renders no template.
    platform_send_config(tenant_id, msg_id, to, subject, body, None, mail)
}

/// A config carrying the PLATFORM transport for an arbitrary message — `body` is the plain-text
/// part, `html` an OPTIONAL separate HTML part (the operator's support alert carries both).
///
/// Same reasoning as [`platform_test_config`]: the platform credential is named explicitly, never
/// resolved from a workspace, so an alert arrives even when a workspace's own mail server is the
/// broken thing. Everything downstream is the one delivery path the worker and every send use.
pub fn platform_send_config(
    tenant_id: Uuid,
    msg_id: Uuid,
    to: &str,
    subject: &str,
    body: &str,
    html: Option<&str>,
    mail: &PlatformMail,
) -> DeliveryConfig {
    DeliveryConfig {
        tenant_id,
        msg_id,
        channel: "email".to_string(),
        to: to.to_string(),
        subject: Some(subject.to_string()),
        body: body.to_string(),
        // `body` stays the TEXT part; the markup, when there is any, rides in `html` below.
        is_html: false,
        html: html.filter(|h| !h.is_empty()).map(str::to_string),
        // The platform transport this app carries is the Mailgun arm; the provider field on the
        // admin row is informational (see `platform_mail_config::resolved`).
        email_provider: "mailgun".to_string(),
        sms_provider: "telnyx".to_string(),
        transport: TransportSource::Platform,
        byok_source: None,
        mailgun_url: Some(mail.url.clone()),
        reply_to: None,
        mailgun_domain: domain_of(&mail.url),
        mailgun_api_key: Some(mail.api_key.clone()),
        telnyx_api_key: None,
        smtp_host: None,
        smtp_port: None,
        smtp_username: None,
        smtp_password: None,
        smtp_tls: true,
        from_email: Some(mail.from.clone()),
        from_name: None,
        refusal: None,
        whatsapp_phone_number_id: None,
        whatsapp_api_token: None,
    }
}

/// Is an HTTP status from a provider worth retrying? False = permanent.
pub fn retryable_status(status: u16) -> bool {
    matches!(status, 408 | 425 | 429) || (500..=599).contains(&status)
}

/// Delay before attempt number `attempt` (1-based count of attempts made so far), in minutes:
/// 2, 4, 8, 16, 32, 60 capped. A transient failure must back off, not hammer the provider.
pub fn backoff_minutes(attempt: i32) -> i64 {
    let shift = attempt.clamp(1, 6) as u32;
    (1i64 << shift).min(60)
}

/// The tenant's `settings->'communications'`, or `{}`.
async fn tenant_comms(db: &PgPool, tenant_id: Uuid) -> Value {
    let settings: Option<Value> =
        sqlx::query_scalar("SELECT settings->'communications' FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .unwrap_or(None)
            .flatten();
    settings.unwrap_or(json!({}))
}

/// Configuration loaded for a single delivery attempt.
#[derive(Debug, Clone)]
pub struct DeliveryConfig {
    pub tenant_id: Uuid,
    pub msg_id: Uuid,
    pub channel: String,
    pub to: String,
    pub subject: Option<String>,
    pub body: String,
    /// True when `body` is HTML (`outbound_messages.is_html`). This app posted only `text=` to
    /// Mailgun, so an HTML body was delivered as the PLAIN-TEXT part — measured live 2026-10-08
    /// (kanban t_feab8aff): a row holding `<h2>Welcome to CoreSwift CRM…` was sent and carried in
    /// the text field. The flag lets the Mailgun arm attach the same bytes as the `html` part too.
    pub is_html: bool,
    /// A SEPARATE HTML part to attach beside `body` (which is then the plain-text part). The
    /// operator's support alert has both: the asker's words as text, and the same words escaped as
    /// markup. `None` leaves every existing send path byte-for-byte as it was.
    pub html: Option<String>,
    pub email_provider: String,
    pub sms_provider: String,
    /// The transport this attempt will use (tenant BYOK / platform / none).
    pub transport: TransportSource,
    /// Which store supplied the workspace's own identity, when `transport` is `Tenant`.
    pub byok_source: Option<&'static str>,
    /// Full send-message endpoint for the resolved transport.
    pub mailgun_url: Option<String>,
    /// `h:Reply-To`, set when the From had to come from the platform rather than the tenant.
    pub reply_to: Option<String>,
    pub mailgun_domain: Option<String>,
    pub mailgun_api_key: Option<String>,
    pub telnyx_api_key: Option<String>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_username: Option<String>,
    pub smtp_password: Option<String>,
    /// STARTTLS for the customer's OWN relay (`smtp_relay`). Default true; a relay on port 25 or a
    /// test sink says false explicitly. Vendor `smtp` (SMTP.com's HTTP API) ignores this.
    pub smtp_tls: bool,
    pub from_email: Option<String>,
    pub from_name: Option<String>,
    /// A REFUSAL decided while the config was being resolved, checked before any provider traffic
    /// (kanban t_198daf74): a queued message whose own From address names a domain this workspace has
    /// NOT verified is refused with the domain named, never silently re-sent from the workspace
    /// identity. `None` = nothing to report, which is every ordinary message.
    pub refusal: Option<String>,
    pub whatsapp_phone_number_id: Option<String>,
    pub whatsapp_api_token: Option<String>,
}

/// Bound anything that came back from a provider before it goes into an error message or a log
/// line: the message must stay readable and must never carry a whole response body.
fn snippet(s: &str) -> String {
    let s = s.trim().replace(['\n', '\r'], " ");
    s.chars().take(200).collect()
}

/// The reserved (RFC 2606 / RFC 6761) domain this destination sits under, if any.
///
/// These names are reserved precisely so they can never exist on the public internet:
/// `example.com|.net|.org`, the `.invalid`, `.test`, `.example` and `.local` TLDs, and `localhost`.
/// They are exactly the names a smoke harness invents (`probe.invalid`, `handset-123@example.com`),
/// and a provider can only ever bounce such a send. Measured on the live provider 2026-09-22, once
/// transactional mail really started leaving the box (t_193e2259): 16 harness rows were *accepted*
/// by Mailgun and bounced with code 498 inside five minutes, on a sending domain shared with every
/// sibling app on the same account — and a sustained bounce rate is how a provider disables a
/// domain. Refusing locally trades a clear, permanent error on one row for a bounce that would cost
/// the whole account, and it also stops a customer's typo'd `@example.com` from bouncing.
pub fn reserved_domain(address: &str) -> Option<String> {
    let domain = address
        .rsplit_once('@')
        .map(|(_, d)| d)
        .unwrap_or(address)
        .trim()
        .trim_matches(|c: char| c == '.' || c == '<' || c == '>' || c.is_whitespace())
        .to_ascii_lowercase();
    let labels: Vec<&str> = domain.split('.').filter(|l| !l.is_empty()).collect();
    match labels.len() {
        0 => None,
        // A bare hostname: only `localhost` is reserved, there is no public TLD for it.
        1 => (labels[0] == "localhost").then_some(domain),
        n => {
            let tld = labels[n - 1];
            if matches!(tld, "invalid" | "test" | "local" | "localhost" | "example") {
                return Some(domain);
            }
            // example.com / example.net / example.org, and anything underneath them.
            if labels[n - 2] == "example" && matches!(tld, "com" | "net" | "org") {
                return Some(domain);
            }
            None
        }
    }
}

/// The refusal for a message the recipient gate blocked, as a pure function so the STORED STATUS is
/// pinned by a test rather than by the call site.
///
/// An address that cannot receive (RFC-reserved name, or a name on this deployment's own sending
/// domain) is `suppressed`: no provider was asked, so a `failed` row would be a delivery failure
/// invented out of nothing and would hide the real ones. A customer suppression (opt-out, complaint,
/// bounce) stays `failed` — the address is real, a human asked us to stop, and the row is the record
/// of that.
fn gate_refusal(reason: &str, undeliverable: bool) -> DeliveryOutcome {
    if undeliverable {
        DeliveryOutcome::cannot_exist(format!(
            "{reason}. Not dispatched — nothing was sent to the provider."
        ))
    } else {
        DeliveryOutcome::permanent(format!(
            "suppressed for this account ({reason}): nothing was sent to the provider"
        ))
    }
}

/// The refusal as a pure function, so the send path and the tests read the same decision and the
/// message a customer sees on the row is the message the tests pin down.
fn refuse_reserved_destination(to: &str) -> Option<DeliveryOutcome> {
    let domain = reserved_domain(to)?;
    Some(DeliveryOutcome::cannot_exist(format!(
        "destination '{to}' cannot exist: '{domain}' is a name reserved by RFC 2606 / RFC 6761 for \
         documentation and tests, so it is unreachable from the internet and no provider can deliver \
         to it. Not dispatched — sending would only produce a bounce against this account."
    )))
}

/// The ROOT of this deployment's own mail domain, read from the configured platform From identity:
/// `CoreSwift CRM Help Desk <no-reply@mail.coreswiftcrm.com>` -> `coreswiftcrm.com`.
///
/// One leading `mail.` label is stripped because that is the SENDING-ONLY subdomain (`domain_of`
/// names the same name for the transport panel), and the root is the domain whose reputation a
/// bounce is charged against.
pub fn own_mail_domain(from: Option<&str>) -> Option<String> {
    platform_identity_domains(from).map(|(root, _)| root)
}

/// The deployment's own sending domains, as a pair: `(root, full)` — a platform From of
/// `no-reply@mail.coreswiftcrm.com` answers `("coreswiftcrm.com", "mail.coreswiftcrm.com")`.
///
/// `root` is the domain whose reputation a bounce is charged against (one leading `mail.` label
/// stripped); `full` is the exact Mailgun domain the endpoint sends through. Both are needed to ask
/// "does this workspace own the app's own mail identity?" — a Private Email row may be recorded as
/// either spelling (kanban t_ac5aac89).
pub fn platform_identity_domains(from: Option<&str>) -> Option<(String, String)> {
    let from = from?.trim();
    let domain = from.rsplit_once('@')?.1;
    let full = domain
        .trim()
        .trim_matches(|c: char| c == '.' || c == '<' || c == '>' || c.is_whitespace())
        .to_ascii_lowercase();
    if full.is_empty() || !full.contains('.') {
        return None;
    }
    let root = full.strip_prefix("mail.").unwrap_or(&full).to_string();
    (!root.is_empty()).then_some((root, full))
}

/// Refuse a destination on THIS deployment's own domain — the app provisions no mailbox there.
///
/// MEASURED 2026-12-09 on this app's own transport (Mailgun events, mail.coreswiftcrm.com): a probe
/// booked appointments for invented addresses at the app's own root domain
/// (`lead.contract.qa.<epoch>@coreswiftcrm.com`) and **7 of 7 were dispatched and hard-bounced
/// `550 5.0.1 Recipient rejected`** — permanent bounces charged to the same sending domain that
/// carries every customer's welcome mail, in an 18-event window. That is the exact shape the
/// reserved-name arm above exists to prevent, one domain over: the address is not RFC-reserved, it
/// is OUR name, and no mailbox is provisioned on it, so no provider can ever deliver there.
///
/// The refusal is `cannot_exist` (recorded `suppressed`, never `failed`): no provider was asked, and
/// blaming a provider that was never contacted would be a false delivery failure on the row.
pub fn refuse_own_domain_destination_with(to: &str, from: Option<&str>) -> Option<DeliveryOutcome> {
    let own = own_mail_domain(from)?;
    let domain = to
        .rsplit_once('@')?
        .1
        .trim()
        .trim_matches(|c: char| c == '.' || c == '<' || c == '>' || c.is_whitespace())
        .to_ascii_lowercase();
    if domain != own && !domain.ends_with(&format!(".{own}")) {
        return None;
    }
    Some(DeliveryOutcome::cannot_exist(format!(
        "destination '{to}' is on this deployment's own mail domain ('{own}'), where the app \
         provisions no mailbox: this name is used to SEND, never to receive, so a message addressed \
         to it can only hard-bounce and that bounce counts against the same sending domain every \
         customer's mail leaves from. Not dispatched — the address is suppressed outbound. Use a \
         real customer address or a reserved test domain (@example.invalid) for test mail."
    )))
}

/// Why `to` can NEVER receive mail, if it cannot — the two static arms of the delivery guard (an
/// RFC 2606 / 6761 reserved name, or a name on this deployment's own sending domain), carrying the
/// SAME sentence a send would have stored.
///
/// The console's re-queue door asks BEFORE it puts a failed message back on the ladder: a row that
/// failed before the guard shipped must be answered "this address cannot receive mail", not
/// re-queued into a second identical failure. `None` means the static arms allow it — the
/// account-level suppression list is a separate read (`mail_compliance::gate`), done by the caller.
pub fn address_cannot_receive(to: &str) -> Option<String> {
    // The OWN-DOMAIN arm deliberately lives in `mail_compliance::gate` instead of here: answering it
    // needs the mailbox table (`private_email_boxes`), and a static string test cannot see whether the
    // address actually exists. Measured 2026-12-10: the blanket arm refused `info@coreswiftcrm.com`
    // AFTER that mailbox had been created and was delivering, i.e. it turned a bounce fix into an
    // outage for every internal address on our own domain. `gate` runs on the same send path
    // (providers::deliver) and refuses only when there is no mailbox and no catch-all.
    refuse_reserved_destination(to).and_then(|outcome| outcome.error)
}

/// Attempt delivery via the configured provider chain.
///
/// EVERY email in this app passes through here — the worker's poll and its retry poll, the manual
/// send, automation, the queued drain and the support mail — so this is where the compliance gate
/// lives (2026-11-19): (1) an address this account was asked to stop mailing is refused before any
/// provider traffic, (2) the opt-out footer is appended for the two stoppable classes, (3) the
/// one-click headers ride along for the transports that can carry them, and (4) every attempt is
/// written to `email_message_log` so a later provider event can be attributed to this account.
/// `mail_class` is chosen by the CALLER because only the caller knows whether it is sending a
/// receipt, a notification or a campaign.
pub async fn deliver(db: &sqlx::PgPool, cfg: &DeliveryConfig, mail_class: &str) -> DeliveryOutcome {
    // ── A SENDER IDENTITY THAT CANNOT BE HONOURED (kanban t_198daf74) ─────────────────────────────
    // A campaign or list may name its own From address. When that address sits on a domain this
    // workspace has NOT verified, the send path refuses HERE, naming the domain — it never quietly
    // falls back to the workspace identity, which would mail a stranger from an address the operator
    // did not choose. Checked before the channel arm so both email and sms rows carry the same reason.
    if let Some(reason) = cfg.refusal.as_deref() {
        return DeliveryOutcome::permanent(reason.to_string());
    }
    if cfg.channel.as_str() != "email" {
        return match cfg.channel.as_str() {
            "sms" => {
                // THE SMS CONSENT GATE, AT THE PROVIDER POINT (kanban t_d9573c38). Every text that
                // reaches Telnyx through this app passes here (the worker drain, automation,
                // campaigns, the manual send), so this is where the local do-not-text list and the
                // shared consent layer's shadow answer are asked a second time — the first check
                // is at the door that queued the row. Same rules as the email gate: `must_block`
                // stops, a missing record is logged and let through, an unreachable service stops.
                let sms_purpose = crate::consent_layer::purpose_for_sms_class(mail_class);
                if let Some(why) =
                    crate::sms_compliance::gate(db, cfg.tenant_id, &cfg.to, sms_purpose).await
                {
                    tracing::info!(msg = %cfg.msg_id, to = %cfg.to, "text withheld by the SMS consent gate");
                    return DeliveryOutcome::consent_blocked(why);
                }
                // THE SMS LEGAL LINE SURFACE (fleet legal library plumbing, 2026-12-15): every text
                // carries the resolved line at send time — surface -> item override -> account
                // default -> sample — never a hard-coded copy in a template.
                let mut cfg2 = cfg.clone();
                if let Ok(doc) = crate::legal_library::resolve_surface(
                    db,
                    cfg.tenant_id,
                    "sms_legal_line",
                    None,
                    true,
                )
                .await
                {
                    let line = doc.body.trim();
                    if !line.is_empty() && !cfg2.body.contains(line) {
                        cfg2.body = format!("{}\n\n{}", cfg2.body.trim_end(), line);
                    }
                }
                deliver_sms(&cfg2).await
            }
            "whatsapp" => deliver_whatsapp(cfg).await,
            other => DeliveryOutcome::permanent(format!("Unknown channel: {}", other)),
        };
    }

    // ── THE MAIL STOP ─────────────────────────────────────────────────────────────────────────────────
    // Set `EMAIL_SENDING_PAUSED=1` and NOTHING sends, on ANY transport, until it is removed.
    //
    // MEASURED 2026-11-26: this check used to live inside `deliver_via_mailgun` under a comment
    // claiming it was "the one place every send reaches". It was not. `deliver_via_smtp` (the
    // SMTP.com vendor API) and `deliver_via_own_smtp` (the customer's own mail server) sit beside it
    // in the same match below and never read the switch — so an operator who stopped mail after a
    // bounce-rate alarm kept mailing every workspace on those two transports, from the one screen
    // that promised the opposite. It now sits ahead of the provider choice and ahead of the
    // compliance gate, so a pause costs no quota, writes no delivery attempt and cannot be
    // transport-dependent.
    //
    // Measured 2026-11-20 (owner's Mailgun dashboard read 37.02% bounces over 30 days): the answer to
    // "stop all mail" cannot be a code change per feature while mail is already going out.
    //
    // DEFERRED, NOT DESTROYED (2026-11-26). This used to be a PERMANENT refusal, which kept the
    // queue from retry-storming a provider we are trying to stop talking to — but it also burned
    // every queued message as `failed` for ever. Measured: the owner's 2026-11-20 stop destroyed real
    // customer notifications (`A promised deadline was missed`, `A ticket you own is close to its
    // deadline`) that were already in the queue. A pause is temporary by definition, so the row now
    // waits it out (see `record_attempt`) and the retry budget is not consumed either: no provider
    // traffic, no lost mail.
    if mail_sending_paused() {
        tracing::warn!(
            to = %cfg.to,
            "SENDING PAUSED by EMAIL_SENDING_PAUSED — this message was refused, not attempted"
        );
        return DeliveryOutcome::paused_until_lifted(
            "Sending is paused for this deployment (EMAIL_SENDING_PAUSED): no mail leaves until it is \
             switched off.",
        );
    }

    let gate = crate::mail_compliance::gate(db, cfg.tenant_id, &cfg.to, mail_class).await;
    if let Some(reason) = gate.blocked.as_deref() {
        tracing::info!(
            msg = %cfg.msg_id,
            to = %cfg.to,
            class = %mail_class,
            reason = %reason,
            "not dispatched: the recipient gate refused this address (suppression or undeliverable)"
        );
        crate::mail_compliance::log_attempt(
            db,
            cfg.tenant_id,
            Some(cfg.msg_id),
            mail_class,
            &cfg.to,
            cfg.subject.as_deref(),
            None,
            "refused_suppressed",
            Some(reason),
        )
        .await;
        return gate_refusal(reason, gate.undeliverable);
    }

    // ── ISOLATION AND ALLOWANCE (2026-11-19) ─────────────────────────────────────────────────
    // `shared` means this message would leave on the PLATFORM's identity, whose reputation every
    // account shares. Those accounts get a deliberately small allowance; an account sending on its
    // own domain gets a large one. Neither is a punishment — it is the blast wall that stops one
    // careless sender from silencing everybody else's receipts and replies.
    let shared = matches!(cfg.transport, TransportSource::Platform) && cfg.byok_source.is_none();
    if let Some(quota) = crate::mail_compliance::quota_for(mail_class, shared, &gate.settings) {
        let refusal = match crate::mail_compliance::watchdog(db, cfg.tenant_id).await {
            Some(reason) => Some(("refused_reputation", reason)),
            None => {
                let (day, hour) =
                    crate::mail_compliance::spent(db, cfg.tenant_id, mail_class).await;
                if day >= quota.daily {
                    Some((
                        "refused_quota",
                        format!(
                            "daily allowance spent ({day} of {} {mail_class} messages in 24h{})",
                            quota.daily,
                            if quota.shared_identity {
                                " on the shared platform identity — connect the account's own domain to send at volume"
                            } else {
                                ""
                            }
                        ),
                    ))
                } else if hour >= quota.hourly {
                    Some((
                        "refused_quota",
                        format!(
                            "hourly allowance spent ({} of {} in the last hour)",
                            hour, quota.hourly
                        ),
                    ))
                } else {
                    None
                }
            }
        };
        if let Some((status, reason)) = refusal {
            tracing::warn!(msg = %cfg.msg_id, to = %cfg.to, class = %mail_class, %reason,
                "not dispatched: allowance or reputation refusal");
            crate::mail_compliance::log_attempt(
                db,
                cfg.tenant_id,
                Some(cfg.msg_id),
                mail_class,
                &cfg.to,
                cfg.subject.as_deref(),
                None,
                status,
                Some(&reason),
            )
            .await;
            return DeliveryOutcome::permanent(reason);
        }
    }

    // ── EVERY LINK BECOMES A SIGNED, PER-RECIPIENT REDIRECT (kanban t_8c8bdba2, t_e7e0e030) ─────
    // This is the ONE gate every email passes — the delivery worker, an automation `send_email`, a
    // campaign step, an inbox send — so the rewrite lives HERE, not in one caller. It used to sit
    // in the worker only; measured live 2026-12-26, an automation email reached the recipient with
    // the raw destination and its click was never counted or tagged, because that path delivers
    // directly. The recipient comes from the outbound_messages row; a message with no contact still
    // sends, it simply cannot be attributed. The opt-out footer is appended AFTER this, and
    // unsubscribe/preference links are never wrapped.
    let mut outgoing = cfg.clone();
    if outgoing.channel == "email" {
        let contact_id: Option<Uuid> = sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT contact_id FROM outbound_messages WHERE id = $1",
        )
        .bind(outgoing.msg_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .flatten();
        if let Some(contact_id) = contact_id {
            match std::env::var("JWT_SECRET") {
                Ok(secret) => {
                    let (new_body, new_html) = crate::tracked_links::rewrite::wrap_for_recipient(
                        db,
                        &secret,
                        outgoing.tenant_id,
                        contact_id,
                        outgoing.msg_id,
                        &outgoing.body,
                        outgoing.is_html,
                        outgoing.html.as_deref(),
                    )
                    .await;
                    outgoing.body = new_body;
                    if new_html.is_some() {
                        outgoing.html = new_html;
                    }
                }
                Err(_) => tracing::warn!(
                    msg = %outgoing.msg_id,
                    "tracked-link rewrite skipped: JWT_SECRET is not in the environment"
                ),
            }
        }
    }
    if !gate.footer_text.is_empty() {
        if outgoing.is_html {
            match outgoing.html.as_mut() {
                Some(html) => html.push_str(&gate.footer_html),
                None => outgoing.body.push_str(&gate.footer_html),
            }
        } else {
            outgoing.body.push_str(&gate.footer_text);
            if let Some(html) = outgoing.html.as_mut() {
                html.push_str(&gate.footer_html);
            }
        }
    }

    let outcome = deliver_email(&outgoing, &gate.headers).await;

    crate::mail_compliance::log_attempt(
        db,
        cfg.tenant_id,
        Some(cfg.msg_id),
        mail_class,
        &cfg.to,
        cfg.subject.as_deref(),
        outcome.provider.as_deref(),
        if outcome.ok { "sent" } else { "failed" },
        outcome.error.as_deref(),
    )
    .await;
    if let Some(provider_id) = outcome.provider_message_id.as_deref() {
        crate::mail_compliance::attach_provider_id(db, cfg.tenant_id, &cfg.to, provider_id).await;
    }
    outcome
}

async fn deliver_email(cfg: &DeliveryConfig, headers: &[(String, String)]) -> DeliveryOutcome {
    // A destination that cannot exist is refused here, before any transport is chosen: this is the
    // last point before provider traffic, and every email path goes through this function (the
    // worker's poll, its retry poll, and the manual send in handlers.rs).
    if let Some(refusal) = refuse_reserved_destination(&cfg.to) {
        tracing::error!(
            msg = %cfg.msg_id,
            to = %cfg.to,
            "refused to dispatch to a reserved destination (permanent, nothing sent to the provider)"
        );
        return refusal;
    }
    // ── FLEET HARNESS ADDRESSES NEVER REACH A RELAY EITHER (kanban t_12a8d509) ─────────────────
    // The arm above covers the names that CANNOT exist (RFC 2606 / 6761). This one covers the names
    // that DO exist and are the fleet's own: `swiftsoftware.dev` / `.net` are real, routable domains,
    // so a message addressed there lands in the operator's own mailbox. Measured on this app's own
    // transport 2026-10-09 20:41 UTC (Mailgun events, mail.coreswiftcrm.com): the credentials mail
    // `Welcome to CoreSwift CRM!` to `csproof-1791578449@swiftsoftware.dev` was `accepted` and then
    // hard-bounced `550 5.1.1 mailbox unavailable`. Nothing is dispatched, and the row records the
    // suppression PERMANENTLY so a retry poll cannot resurrect it — the same treatment, and the same
    // honesty about the row's state, as the neighbouring reserved arm: a mail that was never sent
    // must not sit in the database claiming it was. The credentials door
    // (`auth::signup::send_credentials_email`) suppresses the same class earlier, so an ordinary
    // signup never even queues one of these; this arm is what catches the other nine insert sites,
    // the worker's retry poll and the manual send.
    if let Some(domain) = crate::security::probe_addr::harness_domain(&cfg.to) {
        tracing::error!(
            msg = %cfg.msg_id,
            to = %cfg.to,
            domain = %domain,
            "refused to dispatch to a fleet harness address (permanent, nothing sent to the provider)"
        );
        return DeliveryOutcome::permanent(format!(
            "destination '{}' is on the fleet's own harness class ('{}'): the fleet probes mint \
             accounts at these addresses, so a send can only land in the operator's own mailbox or \
             bounce, and either one burns a delivery against this account's sending reputation. Not \
             dispatched — the address is suppressed outbound (kanban t_12a8d509).",
            cfg.to, domain
        ));
    }
    // ── A TEST IDENTITY IS NOT A RECIPIENT ON ANY DOMAIN (2026-12-02) ──────────────────────────
    // The arm above knows the fleet's own DOMAINS. This one knows the harness STEMS, so an address
    // built on a domain no list carries is still recognised as machinery. Measured live before this
    // shipped: a growth harness queued eleven messages in five minutes to
    // `owner.zzprobe-growth.<hex>@northwind-robotics.com`; the domain is not RFC-reserved and was
    // not on the harness list, so every send left on a real identity and could only bounce. A
    // bounce rate is shared by the whole sending domain, so a test mail is never harmless.
    if let Some(stem) = crate::security::probe_addr::harness_mail_stem(&cfg.to) {
        tracing::error!(
            msg = %cfg.msg_id,
            to = %cfg.to,
            stem = %stem,
            "refused to dispatch to a harness-shaped address (permanent, nothing sent to the provider)"
        );
        return DeliveryOutcome::cannot_exist(format!(
            "destination '{}' is shaped like a fleet test identity ('{}' in the address), so it is \
             a probe rather than a customer mailbox. Not dispatched — a send to it can only bounce \
             and that bounce counts against this account's sending reputation. Use an address on a \
             reserved test domain (for example @example.invalid) for test mail.",
            cfg.to, stem
        ));
    }
    // ── THIS DEPLOYMENT'S OWN DOMAIN IS NOT A MAILBOX (2026-12-09) ─────────────────────────────
    // Measured on this app's own transport: 7 of 7 sends to invented addresses at the app's own
    // root domain were dispatched and hard-bounced `550 5.0.1 Recipient rejected`. Same class as the
    // two arms above — the address cannot receive — but the name is OURS, not RFC-reserved, so only
    // this arm catches it. Nothing is dispatched; the row records a permanent suppression.
    // The own-domain arm is GONE from here on purpose. It refused every address on our own mail
    // domain by string comparison, which cannot see whether the mailbox exists: measured 2026-12-10
    // it withheld info@coreswiftcrm.com AFTER that mailbox had been created and was delivering. The
    // same decision is made above by `mail_compliance::gate`, which reads `private_email_boxes` and
    // `private_email_domains.catch_all_enabled` and refuses only when NOTHING can receive there.
    match cfg.email_provider.as_str() {
        "mailgun" => deliver_via_mailgun(cfg, headers).await,
        // SMTP.com's v4 API takes no arbitrary header block in this app's payload, so its mail
        // carries the visible opt-out footer (which is what the law requires) without the
        // provider-level one-click headers. No live domain uses this arm.
        "smtp" => deliver_via_smtp(cfg).await,
        // THE CUSTOMER'S OWN MAIL SERVER (kanban B208, 2026-11-21). "smtp" above is the VENDOR
        // SMTP.com's HTTP API; this arm speaks SMTP to whatever the account configured — Amazon SES,
        // Postmark, Google Workspace, their own host — so an account is not tied to Mailgun or to one
        // vendor. Same compliance gate, same pause switch, same log: only the transport differs.
        // It carries the gate's opt-out headers too (kanban B219): a plain relay forwards the
        // standard List-Unsubscribe / List-Unsubscribe-Post headers untouched.
        "smtp_relay" => deliver_via_own_smtp(cfg, headers).await,
        other => DeliveryOutcome::permanent(format!("Unknown email provider: {}", other)),
    }
}

/// The signed one-click URL out of the gate's header list, when this message carried one.
///
/// The gate names its headers Mailgun-style (`h:List-Unsubscribe`), which is a form field name, not
/// a message header. A transport that speaks SMTP must put the bare URL in the real header, so the
/// angle brackets are stripped here rather than in each arm.
fn unsubscribe_from_headers(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("h:List-Unsubscribe"))
        .map(|(_, value)| {
            value
                .trim()
                .trim_matches(|c| c == '<' || c == '>')
                .to_string()
        })
        .filter(|url| !url.is_empty())
}

/// The `from` form parameter one Mailgun delivery carries: the header the recipient's client shows.
///
/// One function, so the bytes the provider RECEIVES (`params["from"] = "Name <addr>"`) are the bytes
/// a unit test can pin and the bytes the campaign/broadcast preview reports (kanban t_198daf74).
pub fn mailgun_from_param(cfg: &DeliveryConfig) -> String {
    let from = cfg.from_email.as_deref().unwrap_or("noreply@crm-swift.com");
    crate::sender_identity::from_header(from, cfg.from_name.as_deref())
}

/// Send email through the transport resolved in `load_delivery_config` — the workspace's own
/// Mailgun domain/key, or the platform's. The URL is resolved once, at config time, so this
/// function cannot disagree with the transport the caller reported.
async fn deliver_via_mailgun(
    cfg: &DeliveryConfig,
    headers: &[(String, String)],
) -> DeliveryOutcome {
    let url = match &cfg.mailgun_url {
        Some(u) => u,
        None => {
            return DeliveryOutcome::permanent(format!(
                "{NOT_CONFIGURED_PREFIX}: no Mailgun domain/key on this account and no platform EMAIL_API_URL/EMAIL_API_KEY. Set a provider domain and key in Provider settings."
            ))
        }
    };
    let api_key = match &cfg.mailgun_api_key {
        Some(k) => k,
        None => {
            return DeliveryOutcome::permanent(format!(
                "{NOT_CONFIGURED_PREFIX}: no Mailgun API key ({})",
                cfg.transport.as_str()
            ))
        }
    };
    let domain = cfg
        .mailgun_domain
        .clone()
        .unwrap_or_else(|| url.split("/v3/").nth(1).unwrap_or("").to_string());

    // WHITE-LABEL (David, 2026-11-30: no vendor trace on a client-facing surface; the tenant's
    // display name is the identity). A bare address renders in a mail client as the address alone,
    // so the display name is composed in front of it when the config carries one — the workspace's
    // own name, or the campaign/list choice (kanban t_198daf74) — and the header that goes to the
    // provider is the ONE function the screen preview and the unit tests read.
    let from_header = mailgun_from_param(cfg);

    let mut params = std::collections::HashMap::new();
    params.insert("from", from_header.as_str());
    params.insert("to", cfg.to.as_str());
    params.insert("subject", cfg.subject.as_deref().unwrap_or("No subject"));
    // `text` carries the body exactly as it always has. When the queued body is HTML the SAME bytes
    // also go as the `html` part, so a client that renders HTML sees the markup as markup (and the
    // tenant's branded header block can render) — while a text-only client sees what it saw before.
    params.insert("text", cfg.body.as_str());
    if cfg.is_html {
        params.insert("html", cfg.body.as_str());
    } else if let Some(html) = cfg.html.as_deref().filter(|h| !h.is_empty()) {
        // A caller that built a real HTML part beside its text body (the operator support alert).
        params.insert("html", html);
    }
    // Compliance headers (opt-out + one-click). Absent for transactional mail, which is exempt.
    for (name, value) in headers {
        params.insert(name.as_str(), value.as_str());
    }
    if let Some(reply_to) = cfg.reply_to.as_deref() {
        params.insert("h:Reply-To", reply_to);
    }

    let client = reqwest::Client::new();
    match client
        .post(url)
        .basic_auth("api", Some(api_key))
        .form(&params)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            if (200..300).contains(&status) {
                // Mailgun answers with the id it assigned: {"id":"<...@domain>","message":"Queued..."}
                let provider_message_id = serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(|s| s.to_string()));
                tracing::info!(
                    msg = %cfg.msg_id, transport = cfg.transport.as_str(),
                    byok_source = cfg.byok_source.unwrap_or("platform"),
                    domain = %domain,
                    provider_message_id = provider_message_id.as_deref().unwrap_or("(none returned)"),
                    "Mailgun accepted the message"
                );
                DeliveryOutcome::sent("mailgun", provider_message_id)
            } else {
                let err = format!(
                    "Mailgun returned {} for {}: {}",
                    status,
                    domain,
                    snippet(&body)
                );
                if retryable_status(status) {
                    tracing::warn!(msg = %cfg.msg_id, status, "Mailgun delivery failed (transient)");
                    DeliveryOutcome::transient(err)
                } else {
                    tracing::error!(msg = %cfg.msg_id, status, "Mailgun rejected the message (permanent)");
                    DeliveryOutcome::permanent(err)
                }
            }
        }
        Err(e) => {
            tracing::warn!(msg = %cfg.msg_id, error = %e, "Mailgun request failed (transient)");
            DeliveryOutcome::transient(format!("Mailgun error: {}", e))
        }
    }
}

/// Send email via SMTP.com REST API
/// Deliver through the account's OWN SMTP server (kanban B208).
///
/// This is the arm that removes the lock-in: the account's sending domain says
/// `provider_type = 'smtp_relay'` and carries its own host, port, user and password, and this sends
/// with them. It deliberately REUSES `private_email::providers::smtp::SmtpProvider` rather than
/// speaking SMTP a second time — that provider already carries the pause switch, the multipart body,
/// the inline logo and the attachments, so the two lanes cannot drift.
async fn deliver_via_own_smtp(
    cfg: &DeliveryConfig,
    headers: &[(String, String)],
) -> DeliveryOutcome {
    let host = match cfg.smtp_host.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => h.to_string(),
        None => {
            return DeliveryOutcome::permanent(format!(
                "{NOT_CONFIGURED_PREFIX}: this account sends through its own mail server but no SMTP host is set"
            ))
        }
    };
    let from = match cfg
        .from_email
        .as_deref()
        .map(str::trim)
        .filter(|f| !f.is_empty())
    {
        Some(f) => f.to_string(),
        None => {
            return DeliveryOutcome::permanent(format!(
            "{NOT_CONFIGURED_PREFIX}: no sending address is set for this account's own mail server"
        ))
        }
    };

    let provider_cfg = crate::private_email::providers::ProviderConfig {
        tenant_id: cfg.tenant_id,
        domain_id: Uuid::nil(),
        domain: cfg.mailgun_domain.clone().unwrap_or_default(),
        provider_type: "smtp".to_string(),
        encrypted_api_key: None,
        region: None,
        smtp_host: Some(host.clone()),
        smtp_port: cfg.smtp_port.map(|p| p as i32),
        smtp_username: cfg.smtp_username.clone(),
        // The password is stored SEALED on the domain row; load_provider_config opens it, and this
        // field carries the opened value only for the length of this call.
        encrypted_smtp_password: cfg.smtp_password.clone(),
        smtp_tls: cfg.smtp_tls,
        inbound_mode: "none".to_string(),
        encrypted_webhook_key: None,
        inbound_provider: "none".to_string(),
    };

    let provider = crate::private_email::providers::provider_for(&provider_cfg);
    let subject = cfg.subject.clone().unwrap_or_default();
    let html = cfg.html.clone().unwrap_or_default();
    // `body` is the plain-text part; when the caller only has HTML, the same bytes stand in for the
    // text part rather than sending an empty one (a message with no text part scores worse).
    let text = if cfg.body.trim().is_empty() {
        html.clone()
    } else {
        cfg.body.clone()
    };
    let html_part = if html.trim().is_empty() {
        text.clone()
    } else {
        html
    };

    let opt_out = unsubscribe_from_headers(headers);
    let result = provider
        .send(
            &provider_cfg,
            &from,
            &cfg.to,
            &[],
            &[],
            &subject,
            &text,
            &html_part,
            None,
            &[],
            None,
            // The gate's signed one-click URL, when this is opt-out-class mail. Measured before this
            // (kanban B219): the footer was appended but the header was dropped here, so an account on
            // its own mail server had no one-click button — the one bulk-sender requirement it missed.
            opt_out.as_deref(),
        )
        .await;

    if result.success {
        DeliveryOutcome::sent("smtp_relay", result.provider_message_id)
    } else {
        let reason = result
            .error
            .unwrap_or_else(|| "the mail server refused the message".to_string());
        // A relay that cannot be reached is retryable; a refused credential is not. The message text
        // decides, so a temporary failure is not recorded as permanent (and vice versa).
        let permanent = reason.contains("not configured")
            || reason.contains("paused")
            || reason.contains("Authentication")
            || reason.contains("authentication");
        let mut outcome = DeliveryOutcome::permanent(format!("own mail server ({host}): {reason}"));
        outcome.permanent = permanent;
        outcome
    }
}

async fn deliver_via_smtp(cfg: &DeliveryConfig) -> DeliveryOutcome {
    let api_key = match &cfg.smtp_password {
        Some(k) => k,
        None => return DeliveryOutcome::permanent("SMTP.com API key not configured"),
    };

    let from = cfg.from_email.as_deref().unwrap_or("noreply@crm-swift.com");
    let url = "https://api.smtp.com/v4/messages";

    let payload = serde_json::json!({
        "from": { "email": from, "name": cfg.from_name.as_deref().unwrap_or("CRM Swift") },
        "to": [{ "email": &cfg.to }],
        "subject": cfg.subject.as_deref().unwrap_or("No subject"),
        "textbody": &cfg.body,
    });

    let client = reqwest::Client::new();
    match client
        .post(url)
        .header("Authorization", format!("Bearer {}", api_key))
        .json(&payload)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if (200..300).contains(&status) {
                tracing::info!(msg = %cfg.msg_id, "SMTP.com delivery successful");
                DeliveryOutcome::sent("smtp.com", None)
            } else {
                let body = resp.text().await.unwrap_or_default();
                tracing::warn!(msg = %cfg.msg_id, status = %status, body = %body, "SMTP.com delivery failed");
                let err = format!("SMTP.com returned {}: {}", status, snippet(&body));
                if retryable_status(status) {
                    DeliveryOutcome::transient(err)
                } else {
                    DeliveryOutcome::permanent(err)
                }
            }
        }
        Err(e) => {
            tracing::warn!(msg = %cfg.msg_id, error = %e, "SMTP.com request failed");
            DeliveryOutcome::transient(format!("SMTP.com error: {}", e))
        }
    }
}

/// Send WhatsApp via Meta/WhatsApp Business Cloud API
async fn deliver_whatsapp(cfg: &DeliveryConfig) -> DeliveryOutcome {
    let phone_number_id = match &cfg.whatsapp_phone_number_id {
        Some(id) => id,
        None => return DeliveryOutcome::permanent("WhatsApp phone number ID not configured"),
    };
    let api_token = match &cfg.whatsapp_api_token {
        Some(t) => t,
        None => return DeliveryOutcome::permanent("WhatsApp API token not configured"),
    };

    let url = format!(
        "https://graph.facebook.com/v21.0/{}/messages",
        phone_number_id
    );
    let payload = serde_json::json!({
        "messaging_product": "whatsapp",
        "recipient_type": "individual",
        "to": &cfg.to,
        "type": "text",
        "text": {
            "preview_url": false,
            "body": &cfg.body
        }
    });

    let client = reqwest::Client::new();
    match client
        .post(&url)
        .header("Authorization", format!("Bearer {}", api_token))
        .header("Content-Type", "application/json")
        .json(&payload)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if (200..300).contains(&status) {
                tracing::info!(msg = %cfg.msg_id, "WhatsApp delivery successful");
                DeliveryOutcome::sent("whatsapp", None)
            } else {
                let body = resp.text().await.unwrap_or_default();
                tracing::warn!(msg = %cfg.msg_id, status = %status, body = %body, "WhatsApp delivery failed");
                let err = format!("WhatsApp returned {}: {}", status, snippet(&body));
                if retryable_status(status) {
                    DeliveryOutcome::transient(err)
                } else {
                    DeliveryOutcome::permanent(err)
                }
            }
        }
        Err(e) => {
            tracing::warn!(msg = %cfg.msg_id, error = %e, "WhatsApp request failed");
            DeliveryOutcome::transient(format!("WhatsApp error: {}", e))
        }
    }
}

/// Send SMS via Telnyx REST API
async fn deliver_sms(cfg: &DeliveryConfig) -> DeliveryOutcome {
    // A NUMBER THAT CAN NEVER RECEIVE A TEXT IS NOT HANDED TO THE PROVIDER (2026-11-22). NANP
    // reserves exchange 555 with subscriber 0100–0199 for fiction, so the send can only fail — and a
    // failed send is charged to the same account that carries real customers' texts. Asked FIRST,
    // before the credential: this is the transport every `sms` channel delivery goes through.
    if let Some(reason) = crate::security::probe_addr::undeliverable_number(&cfg.to) {
        tracing::info!(
            msg = %cfg.msg_id,
            reason = %reason,
            "text withheld: the number cannot receive one, so nothing was sent"
        );
        return DeliveryOutcome::unreachable(reason);
    }
    let api_key = match &cfg.telnyx_api_key {
        Some(k) => k,
        None => return DeliveryOutcome::permanent("Telnyx API key not configured"),
    };

    let from = cfg.from_email.as_deref().unwrap_or("+15555555555");
    let url = "https://api.telnyx.com/v2/messages";

    let payload = serde_json::json!({
        "from": from,
        "to": &cfg.to,
        "text": &cfg.body,
    });

    let client = reqwest::Client::new();
    match client
        .post(url)
        .header("Authorization", format!("Bearer {}", api_key))
        .json(&payload)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if (200..300).contains(&status) {
                tracing::info!(msg = %cfg.msg_id, "Telnyx SMS accepted");
                DeliveryOutcome::sent("telnyx", None)
            } else {
                let body = resp.text().await.unwrap_or_default();
                tracing::warn!(msg = %cfg.msg_id, status = %status, body = %body, "Telnyx delivery failed");
                let err = format!("Telnyx returned {}: {}", status, snippet(&body));
                if retryable_status(status) {
                    DeliveryOutcome::transient(err)
                } else {
                    DeliveryOutcome::permanent(err)
                }
            }
        }
        Err(e) => {
            tracing::warn!(msg = %cfg.msg_id, error = %e, "Telnyx request failed");
            DeliveryOutcome::transient(format!("Telnyx error: {}", e))
        }
    }
}

/// The email transport resolved for one attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEmail {
    pub transport: TransportSource,
    pub url: Option<String>,
    pub api_key: Option<String>,
    pub from: Option<String>,
    /// Set only on the platform transport: the workspace's own identity, so replies reach it
    /// even though the From has to be the platform's signable address.
    pub reply_to: Option<String>,
    pub tenant_domain: Option<String>,
}

/// The layering decision, as a pure function: tenant BYOK when BOTH halves are present, else the
/// platform transport, else nothing. No env, no DB — so the policy itself is unit-testable.
///
/// A workspace holding only one half of a BYOK pair is NOT an error to swallow and NOT a reason to
/// redirect mail to a half-configured provider: it falls through to the platform transport (the
/// caller logs which half is missing), because a password reset must go out either way.
pub fn resolve_email(
    tenant_domain: Option<String>,
    tenant_key: Option<String>,
    tenant_from: Option<String>,
    platform: Option<PlatformMail>,
) -> ResolvedEmail {
    match (tenant_domain, tenant_key) {
        (Some(domain), Some(key)) => ResolvedEmail {
            transport: TransportSource::Tenant,
            url: Some(format!("https://api.mailgun.net/v3/{}/messages", domain)),
            api_key: Some(key),
            from: tenant_from,
            reply_to: None,
            tenant_domain: Some(domain),
        },
        (domain, _key) => match platform {
            Some(p) => ResolvedEmail {
                transport: TransportSource::Platform,
                url: Some(p.url),
                api_key: Some(p.api_key),
                from: Some(p.from),
                reply_to: tenant_from,
                tenant_domain: domain,
            },
            None => ResolvedEmail {
                transport: TransportSource::None,
                url: None,
                api_key: None,
                from: tenant_from,
                reply_to: None,
                tenant_domain: domain,
            },
        },
    }
}

/// The same decision when the workspace's identity came from a store that knows its own region and
/// may not set a From at all (the Private Email tab). Kept beside `resolve_email` rather than folded
/// into it so the settings path keeps the exact behaviour its tests pin down.
pub fn resolve_email_byok(byok: ByokMailgun, tenant_from: Option<String>) -> ResolvedEmail {
    let from = byok
        .from
        .clone()
        .or(tenant_from)
        // Its own domain is the one Mailgun signs for, so a `noreply@` on that domain is a valid
        // From; the platform's address would fail DMARC on a domain the platform cannot sign.
        .unwrap_or_else(|| format!("noreply@{}", byok.domain));
    ResolvedEmail {
        transport: TransportSource::Tenant,
        url: Some(byok.endpoint()),
        api_key: Some(byok.api_key.clone()),
        from: Some(from),
        reply_to: None,
        tenant_domain: Some(byok.domain.clone()),
    }
}

/// Layer 2 — the Private Email tab's own store.
///
/// Only a domain Mailgun itself has verified, on the Mailgun provider, with a stored key can win.
/// The gate is deliberately narrow: the synthetic rows every smoke test leaves behind
/// (`*.example.com`, `provider_type='smtp'`, no key, `verified=f`) must keep resolving to the
/// platform transport, or adding this layer becomes a regression for tenants that never
/// configured anything.
///
/// WHICH ROW — the account's MAIN domain, i.e. its EARLIEST verified Mailgun row, the same
/// definition `account_main_domain()` uses (kanban t_ac5aac89). This used to be the NEWEST row, so
/// every domain an account added silently re-branded all of its platform mail: the SwiftSoftware
/// workspace held sixteen (its own domains plus every product's), so adding `missedcallrespondr.com`
/// moved CoreSwift's own mail onto another product's brand. A brand identity must be stable, and the
/// first domain an account proves is the one it signs up with. A workspace that wants a DIFFERENT
/// domain still says so explicitly by setting `mailgun_domain` + `mailgun_api_key` (layer 1).
pub async fn private_mailgun_byok(db: &PgPool, tenant_id: Uuid) -> Option<ByokMailgun> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        r#"SELECT domain, mailgun_api_key, mailgun_region
             FROM private_email_domains
            WHERE tenant_id = $1
              AND provider_type = 'mailgun'
              AND verified
              AND mailgun_api_key <> ''
            ORDER BY created_at ASC
            LIMIT 1"#,
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .inspect_err(|e| tracing::warn!(error = %e, "private_email_domains lookup failed — using the platform mail transport"))
    .ok()
    .flatten();
    let (domain, sealed, region) = row?;

    // The stored key is `enc:v1:` ciphertext; `secret_box::open` is the app-wide reader and never
    // fails. Empty means THIS deployment cannot read it — which is not an identity, and must not
    // become a transport that 401s every message.
    let api_key = crate::secret_box::open(tenant_id, &sealed);
    if api_key.trim().is_empty() {
        tracing::warn!(
            tenant = %tenant_id,
            domain = %domain,
            "Private Email domain is verified but its stored Mailgun key cannot be opened — using the platform mail transport"
        );
        return None;
    }
    ByokMailgun::new(
        Some(domain),
        Some(api_key),
        None,
        Some(region),
        ByokSource::PrivateEmail,
    )
}

/// Does this workspace hold THIS deployment's own sending domain among its verified domains?
///
/// That workspace is the app's operator: the domains it holds are the brands of ITS businesses (and
/// of every sibling product), so none of them is CoreSwift's identity. Its mail leaves on the
/// platform transport — `mail.coreswiftcrm.com` with the app's own From — which is what makes
/// CoreSwift's own transactional mail branded CoreSwift (kanban t_ac5aac89). Any other workspace
/// keeps its own verified domain; a workspace that wants a specific different domain says so with
/// `mailgun_domain` + `mailgun_api_key` (layer 1), which is read before this rule.
pub(crate) async fn owns_platform_identity(
    db: &PgPool,
    tenant_id: Uuid,
    platform: Option<&PlatformMail>,
) -> bool {
    let Some((root, full)) = platform_identity_domains(platform.map(|p| p.from.as_str())) else {
        return false;
    };
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM private_email_domains \
          WHERE tenant_id = $1 AND provider_type = 'mailgun' AND verified \
            AND lower(domain) IN ($2, $3))",
    )
    .bind(tenant_id)
    .bind(&root)
    .bind(&full)
    .fetch_one(db)
    .await
    .inspect_err(|e| tracing::warn!(error = %e, "platform-identity lookup failed — resolving the account's own domain"))
    .unwrap_or(false)
}

/// Layer 2 as the SEND PATH resolves it: the account's main verified Mailgun domain, EXCEPT for the
/// workspace that owns this deployment's own mail root — see `owns_platform_identity`.
///
/// One entry point so the delivery path and the provider panel (`GET /api/comms/providers`) cannot
/// disagree about which transport this workspace's mail uses.
pub async fn private_byok_for(
    db: &PgPool,
    tenant_id: Uuid,
    platform: Option<&PlatformMail>,
) -> Option<ByokMailgun> {
    if owns_platform_identity(db, tenant_id, platform).await {
        tracing::info!(
            tenant = %tenant_id,
            byok_source = ByokSource::PrivateEmail.as_str(),
            "account holds this deployment's own mail domain — its platform mail carries the app's own sending identity, not one of its product domains"
        );
        return None;
    }
    private_mailgun_byok(db, tenant_id).await
}

/// Load delivery configuration, resolving WHICH transport this attempt uses (see `resolve_email`).
pub async fn load_delivery_config(
    db: &PgPool,
    msg_id: Uuid,
    tenant_id: Uuid,
    channel: &str,
    to: &str,
    subject: Option<String>,
    body: &str,
) -> DeliveryConfig {
    // The queue decides this (`email::queue_outbound_message` writes it with the body); a row that
    // predates migration 117 reads `false`, i.e. exactly the `text=`-only behaviour it had.
    let is_html: bool = sqlx::query_scalar("SELECT is_html FROM outbound_messages WHERE id = $1")
        .bind(msg_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or(false);

    let comms = tenant_comms(db, tenant_id).await;

    let field = |k: &str| -> Option<String> {
        comms
            .get(k)
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };

    let tenant_domain = field("mailgun_domain");
    let tenant_key = field("mailgun_api_key");
    let tenant_from = field("from_email");

    if tenant_domain.is_some() != tenant_key.is_some() {
        tracing::warn!(
            tenant = %tenant_id,
            mailgun_domain_set = tenant_domain.is_some(),
            mailgun_api_key_set = tenant_key.is_some(),
            "Account has half a Mailgun configuration — falling back to a verified Private Email domain, else the platform mail transport"
        );
    }

    let settings_byok = ByokMailgun::new(
        tenant_domain.clone(),
        tenant_key.clone(),
        tenant_from.clone(),
        None,
        ByokSource::Settings,
    );
    // The platform transport is read ONCE: it is both this app's own sending identity (the
    // ownership question layer 2 asks) and the fallback the last arm below sends through, so it must
    // not be read twice and drift between the two reads (kanban t_ac5aac89).
    let platform = super::platform_mail_config::resolved(db)
        .await
        .map(|t| t.mail());
    // Layer 2 is consulted only when the explicit provider settings hold no complete pair, so a
    // workspace that configured both halves keeps sending exactly as it did.
    let private_byok = if settings_byok.is_none() {
        private_byok_for(db, tenant_id, platform.as_ref()).await
    } else {
        None
    };
    let byok = pick_byok(settings_byok, private_byok);
    if let Some(ref b) = byok {
        tracing::info!(
            tenant = %tenant_id,
            byok_source = b.source.as_str(),
            domain = %b.domain,
            "Account sending identity resolved for this delivery"
        );
    }

    // Read the source before the candidate is consumed by the match below (`as_str` is `'static`,
    // so this does not borrow it).
    let byok_source = byok.as_ref().map(|b| b.source.as_str());

    let resolved = match byok {
        Some(b) => resolve_email_byok(b, tenant_from.clone()),
        // Nothing the workspace owns qualifies: the settings half (if any) rides along exactly as
        // before, so a platform attempt still names the workspace's own address as Reply-To.
        // The platform transport is read from the ADMIN-EDITABLE row first and the environment
        // second (`platform_mail_config`), so a credential rotated in the panel takes effect on the
        // next delivery with no redeploy (kanban t_6a330ed2).
        None => resolve_email(
            tenant_domain.clone(),
            tenant_key,
            tenant_from.clone(),
            platform,
        ),
    };

    // WHITE-LABEL FROM NAME (David, 2026-11-30). On the tenant's own lane the From header carries
    // the workspace's identity, and the mail client shows a bare address unless a display name is
    // composed in front of it. The name comes from the ONE branding store (`email_from`, which falls
    // back to the business name) so the portal email, the portal page and the console cannot name the
    // business differently. The platform lane is untouched: that header is the platform's own.
    let branding_from_name = if resolved.transport == TransportSource::Tenant {
        let ident = crate::branding::identity(db, tenant_id).await;
        Some(ident.email_from).filter(|n| !n.trim().is_empty())
    } else {
        None
    };

    let mut cfg = DeliveryConfig {
        tenant_id,
        msg_id,
        channel: channel.to_string(),
        to: to.to_string(),
        subject,
        body: body.to_string(),
        is_html,
        html: None,
        email_provider: field("email_provider").unwrap_or_else(|| "mailgun".to_string()),
        sms_provider: field("sms_provider").unwrap_or_else(|| "telnyx".to_string()),
        transport: resolved.transport,
        byok_source,
        mailgun_url: resolved.url,
        reply_to: resolved.reply_to,
        mailgun_domain: resolved.tenant_domain,
        mailgun_api_key: resolved.api_key,
        telnyx_api_key: field("telnyx_api_key"),
        whatsapp_phone_number_id: field("whatsapp_phone_number_id"),
        whatsapp_api_token: field("whatsapp_api_token"),
        smtp_host: field("smtp_host"),
        smtp_port: comms
            .get("smtp_port")
            .and_then(|v| v.as_u64())
            .map(|p| p as u16),
        smtp_username: field("smtp_username"),
        smtp_password: field("smtp_password"),
        smtp_tls: true,
        from_email: resolved.from,
        from_name: field("from_name").or(branding_from_name),
        refusal: None,
    };

    // ── THE MESSAGE'S OWN FROM IDENTITY (kanban t_198daf74) ─────────────────────────────────────────
    // A campaign or a list may send as its own address and display name. The SNAPSHOT written when
    // the row was queued is the only input, so editing the campaign later cannot rewrite a message
    // already in flight. No snapshot = the config above, byte-for-byte what every existing row gets.
    let ov = crate::sender_identity::snapshot(db, tenant_id, msg_id).await;
    if !ov.is_empty() {
        if ov.from_address.is_some() {
            apply_named_sender(db, &mut cfg, NamedLane::Domain, &ov).await;
        } else if let Some(name) = ov.from_name.as_deref() {
            // A NAME with no address keeps the workspace address and only takes the display name.
            cfg.from_name = Some(name.to_string());
        }
    }
    cfg
}

/// Which sending domain a NAMED sender's lane is built on (kanban t_198daf74).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedLane {
    /// An ordinary message (broadcast / list mail): the verified domain the address sits on.
    Domain,
    /// The automation lane (campaigns, automations): `mg.<the domain the address sits on>`.
    AutomationSubdomain,
}

/// Re-point an already-resolved config at the From identity the MESSAGE ITSELF named — the message's
/// own campaign/list choice, never the workspace's.
///
/// The named domain must be a VERIFIED sending domain of this workspace; when it is not, the config
/// is left carrying a `refusal` that NAMES the domain (see [`DeliveryConfig::refusal`]), so `deliver`
/// refuses before any provider traffic instead of silently mailing from the workspace identity.
/// Credentials are never invented: the workspace's own relay for that domain when it brought one, else
/// its Mailgun key for that domain, else the account-wide Mailgun key (the same ladder the automation
/// lane already resolves), else a refusal that says which domain lacks a key.
async fn apply_named_sender(
    db: &PgPool,
    cfg: &mut DeliveryConfig,
    lane: NamedLane,
    ov: &crate::sender_identity::SenderChoice,
) {
    let Some(addr) = ov.from_address.as_deref() else {
        return;
    };
    let tenant_id = cfg.tenant_id;
    let Some(base) = crate::sender_identity::address_domain(addr) else {
        cfg.refusal = Some(format!(
            "The sender address '{addr}' cannot be used: it is not a usable email address. Nothing was sent."
        ));
        return;
    };
    if !crate::sender_identity::domain_verified(db, tenant_id, &base).await {
        cfg.refusal = Some(format!(
            "This message was queued to send as {addr}, but the domain {base} is not a verified \
             sending domain on this workspace. Nothing was sent — verify {base} in Inbox -> Email \
             Domains & Sending, or clear the campaign/list sender."
        ));
        return;
    }

    let sending = match lane {
        NamedLane::Domain => base.clone(),
        NamedLane::AutomationSubdomain => automation_domain_for(db, tenant_id, &base).await,
    };
    // The identity is REPLACED WHOLE: the chosen address and the chosen name. A name that was not
    // chosen is deliberately not filled from the workspace, which would compose a third identity
    // ("ZaarHub <david@city.com>") nobody asked for.
    cfg.from_email = Some(addr.to_string());
    cfg.from_name = ov.from_name.clone();
    cfg.mailgun_domain = Some(sending.clone());
    cfg.byok_source = Some(ByokSource::PrivateEmail.as_str());
    cfg.transport = TransportSource::Tenant;

    // The workspace's own relay for this domain wins when it brought one (kanban B208).
    if let Some(own) = own_smtp_lane(db, tenant_id, &base).await {
        cfg.email_provider = "smtp_relay".to_string();
        cfg.mailgun_url = None;
        cfg.mailgun_api_key = None;
        cfg.smtp_host = Some(own.host);
        cfg.smtp_port = own.port;
        cfg.smtp_username = own.username;
        cfg.smtp_password = own.password;
        cfg.smtp_tls = own.tls;
        return;
    }

    let key = match mailgun_key_for_domain(db, tenant_id, &base).await {
        Some(k) => Some(k),
        None => private_mailgun_byok(db, tenant_id)
            .await
            .map(|b| (b.api_key, b.region.unwrap_or_else(|| "us".to_string()))),
    };
    cfg.email_provider = "mailgun".to_string();
    cfg.smtp_host = None;
    cfg.smtp_port = None;
    cfg.smtp_username = None;
    cfg.smtp_password = None;
    match key {
        Some((api_key, region)) => {
            cfg.mailgun_url = Some(mailgun_endpoint(&sending, Some(&region)));
            cfg.mailgun_api_key = Some(api_key);
            cfg.transport = TransportSource::Tenant;
        }
        None => {
            cfg.mailgun_url = Some(mailgun_endpoint(&sending, Some("us")));
            cfg.mailgun_api_key = None;
            cfg.transport = TransportSource::None;
            cfg.refusal = Some(format!(
                "This message was queued to send as {addr}, but no Mailgun key is stored for the \
                 sending domain {base}. Nothing was sent."
            ));
        }
    }
}

/// The automation lane's sending subdomain for a main domain: `mg.<domain>` (kanban t_044d5d62).
///
/// Derived, never typed: every account's automation mail leaves from `mg.<its main domain>`, so an
/// automated blast shares no reputation with the main domain a human's replies arrive on. The
/// prefix is a DNS label glued to the LEFT of the base domain, so the base must not carry a scheme
/// or trailing dot.
pub fn automation_subdomain(base_domain: &str) -> String {
    let base = base_domain
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.');
    format!("mg.{base}")
}

/// The automation sending domain for a base domain given the host the account CHOSE for its
/// automation lane (`tenants.settings->'domains'->'automation'->'host'`, set through
/// GET/PUT /api/mail-compliance/domains/lanes — kanban t_a2ab1697).
///
/// A chosen host WINS when it belongs to this base domain (the base itself or a name under it), so
/// an account that picked `send.acme.com` for `acme.com` has every automation message leave from
/// that host. No chosen host — or one outside this base, e.g. a campaign whose own From sits on
/// another of the account's verified domains — keeps the derived `mg.<base>` default.
pub fn automation_sending_domain(chosen_host: Option<&str>, base_domain: &str) -> String {
    let base = base_domain
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if let Some(host) = chosen_host {
        let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if !h.is_empty() && h.contains('.') && (h == base || h.ends_with(&format!(".{base}"))) {
            return h;
        }
    }
    automation_subdomain(&base)
}

/// The account's CHOSEN automation lane host, if it set one. `None` = the derived `mg.<base>`
/// default applies. Read on every automation send, so the lane screen's choice and the send path
/// cannot disagree.
pub async fn chosen_automation_host(db: &PgPool, tenant_id: Uuid) -> Option<String> {
    let host: Option<String> = sqlx::query_scalar(
        "SELECT settings->'domains'->'automation'->>'host' FROM tenants WHERE id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .inspect_err(
        |e| tracing::warn!(tenant = %tenant_id, error = %e, "chosen automation host lookup failed"),
    )
    .ok()
    .flatten();
    host.map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|h| !h.is_empty())
}

/// The automation lane's sending domain for a base domain: the account's chosen host when it has
/// one under this base, else `mg.<base>` (kanban t_a2ab1697).
pub async fn automation_domain_for(db: &PgPool, tenant_id: Uuid, base_domain: &str) -> String {
    let chosen = chosen_automation_host(db, tenant_id).await;
    automation_sending_domain(chosen.as_deref(), base_domain)
}

/// The automation sending domain for an ACCOUNT: its chosen host when set, else `mg.<main domain>`.
pub async fn account_automation_domain(db: &PgPool, tenant_id: Uuid) -> Option<String> {
    let base = account_main_domain(db, tenant_id).await?;
    Some(automation_domain_for(db, tenant_id, &base).await)
}

/// The longest of `claimed_domains` that `automation_domain` is or sits under. `None` = no match.
pub fn automation_base_match(
    automation_domain: &str,
    claimed_domains: &[String],
) -> Option<String> {
    let dom = automation_domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let mut best: Option<String> = None;
    for d in claimed_domains {
        let d = d.trim().trim_end_matches('.').to_ascii_lowercase();
        if d.is_empty() || !(dom == d || dom.ends_with(&format!(".{d}"))) {
            continue;
        }
        match &best {
            Some(b) if b.len() >= d.len() => {}
            _ => best = Some(d),
        }
    }
    best
}

/// The base domain an automation sending domain belongs to: the claimed domain it sits on (longest
/// match), else the historical `mg.` prefix strip. A CHOSEN host (`send.acme.com`) has no `mg.`
/// prefix, so the prefix strip alone would hand the credential and reply-to lookups a domain the
/// account never claimed (kanban t_a2ab1697).
pub fn automation_base_of(automation_domain: &str, claimed_domains: &[String]) -> String {
    if let Some(b) = automation_base_match(automation_domain, claimed_domains) {
        return b;
    }
    let dom = automation_domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    dom.strip_prefix("mg.").unwrap_or(&dom).to_string()
}

/// [`automation_base_of`] over the account's claimed domains (read from the DB).
///
/// VERIFIED rows decide first (kanban t_a2ab1697): an unverified or failed-check row that happens
/// to suffix-match must never out-rank the account's real verified base for the longest-match
/// tie-break, or the credential and reply-to lookups would read the wrong domain. Every row
/// (verified or not, Mailgun or the account's own relay) is the fallback, so a domain that has not
/// finished verifying yet still resolves its own `mg.` lane exactly as before.
pub async fn automation_base_domain(
    db: &PgPool,
    tenant_id: Uuid,
    automation_domain: &str,
) -> String {
    let verified: Vec<String> = sqlx::query_scalar(
        "SELECT domain FROM private_email_domains WHERE tenant_id = $1 AND verified",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    if let Some(b) = automation_base_match(automation_domain, &verified) {
        return b;
    }
    let claimed: Vec<String> =
        sqlx::query_scalar("SELECT domain FROM private_email_domains WHERE tenant_id = $1")
            .bind(tenant_id)
            .fetch_all(db)
            .await
            .unwrap_or_default();
    automation_base_of(automation_domain, &claimed)
}

/// The account's MAIN domain: its earliest verified Mailgun `private_email_domains` row. Automation
/// derives its subdomain (`mg.<main>`) from this, so the definition lives in ONE place and every
/// automation sender resolves the same "main domain".
pub async fn account_main_domain(db: &PgPool, tenant_id: Uuid) -> Option<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT domain FROM private_email_domains \
          WHERE tenant_id = $1 AND provider_type = 'mailgun' AND verified \
          ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .inspect_err(|e| {
        tracing::warn!(
            tenant = %tenant_id,
            error = %e,
            "account_main_domain lookup failed — automation has no base domain to derive from"
        )
    })
    .ok()
    .flatten()
}

/// The account's Mailgun credential for a domain: `(api_key, region)`, opened with the app-wide
/// reader. `None` when the domain has no stored key, or the key cannot be opened.
async fn mailgun_key_for_domain(
    db: &PgPool,
    tenant_id: Uuid,
    domain: &str,
) -> Option<(String, String)> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT mailgun_api_key, mailgun_region FROM private_email_domains \
          WHERE tenant_id = $1 AND domain = $2 AND provider_type = 'mailgun' \
            AND mailgun_api_key <> '' LIMIT 1",
    )
    .bind(tenant_id)
    .bind(domain)
    .fetch_optional(db)
    .await
    .inspect_err(|e| tracing::warn!(tenant = %tenant_id, domain = %domain, error = %e, "automation key lookup failed"))
    .ok()
    .flatten();
    let (sealed, region) = row?;
    let key = crate::secret_box::open(tenant_id, &sealed);
    if key.trim().is_empty() {
        return None;
    }
    Some((key, region))
}

/// Does Mailgun call `host` an ACTIVE sending domain — asked with the SAME credential the automation
/// lane sends with (the base domain's key, else the account's BYOK Mailgun key)?
///
/// `Some(true)` = Mailgun verified the domain's records on this account; `Some(false)` = Mailgun
/// answered and the host is NOT active there (404 = no such domain on this account, or another
/// state); `None` = the question could not be asked (no credential, 401, 5xx, network). `None` is
/// UNDETERMINED and never "ready".
///
/// This is the readiness test for the AUTOMATION lane (kanban t_d8b4bab4): a Mailgun sending
/// subdomain carries NO address record, so the old "does the host resolve" test could never pass
/// one — send.zaarhub.com was ACTIVE and delivering while the screen read `waiting_on_records`.
/// A DNS-only proof is too loose in the other direction: mg.bvpremiereproducts.com carries Mailgun
/// SPF + MX records yet Mailgun answers 404 for it on the account that would send its mail, so
/// Mailgun's own answer is what decides.
pub async fn automation_host_is_mailgun_active(
    db: &PgPool,
    tenant_id: Uuid,
    base_domain: &str,
    host: &str,
) -> Option<bool> {
    let (api_key, region) = match mailgun_key_for_domain(db, tenant_id, base_domain).await {
        Some(k) => k,
        None => {
            let byok = private_mailgun_byok(db, tenant_id).await?;
            (
                byok.api_key,
                byok.region.unwrap_or_else(|| "us".to_string()),
            )
        }
    };
    let base_url = if region.eq_ignore_ascii_case("eu") {
        "https://api.eu.mailgun.net"
    } else {
        "https://api.mailgun.net"
    };
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .ok()?;
    // v4 first (it answers the domain object on this account); a 404 there may only mean an older
    // account without the v4 route, so v3 gets the same question before "not a domain here".
    for path in [format!("/v4/domains/{host}"), format!("/v3/domains/{host}")] {
        let resp = client
            .get(format!("{base_url}{path}"))
            .basic_auth("api", Some(&api_key))
            .send()
            .await
            .inspect_err(
                |e| tracing::warn!(error = %e, host = %host, "Mailgun domain-state lookup failed"),
            )
            .ok()?;
        let status = resp.status();
        if status.is_success() {
            let body: serde_json::Value = resp.json().await.ok()?;
            return Some(mailgun_domain_body_is_active(&body));
        }
        if status.as_u16() != 404 {
            // 401/403 = this credential cannot answer; 5xx = Mailgun is unwell. Undetermined.
            return None;
        }
    }
    Some(false)
}

/// Read `domain.state` out of a Mailgun domain object (pure, unit-tested).
pub fn mailgun_domain_body_is_active(body: &serde_json::Value) -> bool {
    body.get("domain")
        .and_then(|d| d.get("state"))
        .or_else(|| body.get("state"))
        .and_then(|s| s.as_str())
        .map(|s| s.eq_ignore_ascii_case("active"))
        .unwrap_or(false)
}

/// The address replies to automation mail must land on: the account's private inbox on the main
/// domain. `support@` first (the published help address), then the first active mailbox, so a reply
/// to `noreply@mg.<domain>` is never answered by a mailbox that does not exist.
pub async fn account_primary_inbox(
    db: &PgPool,
    tenant_id: Uuid,
    base_domain: &str,
) -> Option<String> {
    if let Some(support) = sqlx::query_scalar::<_, String>(
        "SELECT b.email_address FROM private_email_boxes b \
           JOIN private_email_domains d ON d.id = b.domain_id \
          WHERE b.tenant_id = $1 AND d.domain = $2 AND b.status = 'active' \
            AND lower(b.local_part) = 'support' LIMIT 1",
    )
    .bind(tenant_id)
    .bind(base_domain)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    {
        return Some(support);
    }
    sqlx::query_scalar::<_, String>(
        "SELECT b.email_address FROM private_email_boxes b \
           JOIN private_email_domains d ON d.id = b.domain_id \
          WHERE b.tenant_id = $1 AND d.domain = $2 AND b.status = 'active' \
          ORDER BY b.created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(base_domain)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// Load the delivery config for the AUTOMATION lane: the message leaves from `mg.<base-domain>`,
/// sent with the account's own Mailgun credential, and a reply is redirected to the account's
/// private inbox (`h:Reply-To`). This is the lane-split half of David's rule (kanban t_044d5d62):
/// the ordinary `load_delivery_config` keeps the main-domain identity, this one never touches it.
/// The account's OWN SMTP relay for a base domain, when it has configured one.
///
/// `provider_type = 'smtp_relay'` on the sending-domain row is the flag; the host/port/user/password
/// live on the same row and the password is SEALED, so this opens it with the app's own
/// `load_provider_config` rather than reading the column raw. Returns `None` when the account has not
/// chosen its own relay, which leaves the Mailgun ladder byte-for-byte as it was.
struct OwnSmtpLane {
    host: String,
    port: Option<u16>,
    username: Option<String>,
    password: Option<String>,
    tls: bool,
    from_email: String,
}

async fn own_smtp_lane(db: &PgPool, tenant_id: Uuid, base_domain: &str) -> Option<OwnSmtpLane> {
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, provider_type FROM private_email_domains \
          WHERE tenant_id = $1 AND domain = $2 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(tenant_id)
    .bind(base_domain)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();

    let (domain_id, provider_type) = row?;
    if !provider_type.eq_ignore_ascii_case("smtp_relay") {
        return None;
    }

    let cfg = match crate::private_email::send_handler::load_provider_config(
        db, domain_id, tenant_id,
    )
    .await
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(tenant = %tenant_id, domain = %base_domain, error = %e,
                "own-SMTP lane selected but its configuration could not be read — this send will be refused, not silently sent as Mailgun");
            return None;
        }
    };

    let host = cfg.smtp_host.clone().filter(|h| !h.trim().is_empty())?;
    // Many relays require From to be the authenticated mailbox; when the username IS an address, use
    // it, otherwise send as the account's own domain address.
    let from_email = cfg
        .smtp_username
        .clone()
        .filter(|u| u.contains('@'))
        .unwrap_or_else(|| format!("noreply@{base_domain}"));

    Some(OwnSmtpLane {
        host,
        port: cfg.smtp_port.map(|p| p as u16),
        username: cfg.smtp_username.clone(),
        password: cfg.encrypted_smtp_password.clone(),
        tls: cfg.smtp_tls,
        from_email,
    })
}

pub async fn load_automation_delivery_config(
    db: &PgPool,
    msg_id: Uuid,
    tenant_id: Uuid,
    automation_domain: &str,
    to: &str,
    subject: Option<String>,
    body: &str,
) -> DeliveryConfig {
    let is_html: bool = sqlx::query_scalar("SELECT is_html FROM outbound_messages WHERE id = $1")
        .bind(msg_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or(false);

    // A chosen automation host (`send.acme.com`) carries no `mg.` prefix, so the base is the
    // claimed domain it sits on, not a prefix strip (kanban t_a2ab1697).
    let base_domain = automation_base_domain(db, tenant_id, automation_domain).await;

    // THE LANE HOST IS RESOLVED AT SEND TIME (kanban t_dc28487e): a row can carry the host that was
    // current when it was created (or when it failed), and the workspace may since have chosen a
    // different `domains.automation.host` for this base domain — sending on the stale, retired host
    // is a 401 every time. Resolve the current lane host for the row's own base, exactly as a fresh
    // row would, so the stored value can never pin a message to a dead host.
    let automation_domain = automation_domain_for(db, tenant_id, &base_domain).await;

    // The automation lane's credential is the account's own Mailgun key: the domain the account
    // already sends its main domain through (the key is account-wide in Mailgun). The BASE domain's
    // row is the first source; any verified Mailgun row is the fallback, so an account whose main
    // domain was renamed still resolves.
    let key = match mailgun_key_for_domain(db, tenant_id, &base_domain).await {
        Some(k) => Some(k),
        None => private_mailgun_byok(db, tenant_id)
            .await
            .map(|b| (b.api_key, b.region.unwrap_or_else(|| "us".to_string()))),
    };

    let reply_to = account_primary_inbox(db, tenant_id, &base_domain).await;

    // ── THE ACCOUNT'S OWN MAIL SERVER WINS WHEN IT IS SET (kanban B208, 2026-11-21) ────────────
    // A customer who brings their own relay (SES, Postmark, their host) is not locked to Mailgun:
    // the sending domain carries `provider_type = 'smtp_relay'` plus its own host/port/user/password,
    // and this lane sends through THAT. Read before the Mailgun ladder so an account holding both
    // does what its configuration says, and fall through silently when it holds neither.
    if let Some(own) = own_smtp_lane(db, tenant_id, &base_domain).await {
        let mut cfg = DeliveryConfig {
            tenant_id,
            msg_id,
            channel: "email".to_string(),
            to: to.to_string(),
            subject,
            body: body.to_string(),
            is_html,
            html: None,
            email_provider: "smtp_relay".to_string(),
            sms_provider: "telnyx".to_string(),
            transport: TransportSource::Tenant,
            byok_source: Some(ByokSource::PrivateEmail.as_str()),
            mailgun_url: None,
            reply_to,
            mailgun_domain: Some(automation_domain.to_string()),
            mailgun_api_key: None,
            telnyx_api_key: None,
            smtp_host: Some(own.host),
            smtp_port: own.port,
            smtp_username: own.username,
            smtp_password: own.password,
            smtp_tls: own.tls,
            from_email: Some(own.from_email),
            from_name: None,
            refusal: None,
            whatsapp_phone_number_id: None,
            whatsapp_api_token: None,
        };
        // A campaign's own From identity (kanban t_198daf74): its domain becomes the lane's base, so
        // the sending domain is `mg.<that domain>` and the From is the address the campaign named.
        let ov = crate::sender_identity::snapshot(db, tenant_id, msg_id).await;
        if !ov.is_empty() {
            if ov.from_address.is_some() {
                apply_named_sender(db, &mut cfg, NamedLane::AutomationSubdomain, &ov).await;
            } else if let Some(name) = ov.from_name.as_deref() {
                cfg.from_name = Some(name.to_string());
            }
        }
        return cfg;
    }

    let (transport, url, api_key, byok_source) = match key {
        Some((api_key, region)) => (
            TransportSource::Tenant,
            Some(mailgun_endpoint(&automation_domain, Some(&region))),
            Some(api_key),
            Some(ByokSource::Automation.as_str()),
        ),
        // No credential: leave the endpoint URL set so the delivery arm names the automation domain
        // in its permanent refusal, but carry no key — a lane with no credential must fail loudly,
        // never silently fall back onto the platform's (or the main domain's) sending identity.
        None => (
            TransportSource::None,
            Some(mailgun_endpoint(&automation_domain, Some("us"))),
            None,
            None,
        ),
    };

    let mut cfg = DeliveryConfig {
        tenant_id,
        msg_id,
        channel: "email".to_string(),
        to: to.to_string(),
        subject,
        body: body.to_string(),
        is_html,
        html: None,
        email_provider: "mailgun".to_string(),
        sms_provider: "telnyx".to_string(),
        transport,
        byok_source,
        mailgun_url: url,
        reply_to,
        mailgun_domain: Some(automation_domain.to_string()),
        mailgun_api_key: api_key,
        telnyx_api_key: None,
        smtp_host: None,
        smtp_port: None,
        smtp_username: None,
        smtp_password: None,
        smtp_tls: true,
        from_email: Some(format!("noreply@{automation_domain}")),
        from_name: None,
        refusal: None,
        whatsapp_phone_number_id: None,
        whatsapp_api_token: None,
    };
    // A campaign's own From identity (kanban t_198daf74), the same rule as the relay arm above.
    let ov = crate::sender_identity::snapshot(db, tenant_id, msg_id).await;
    if !ov.is_empty() {
        if ov.from_address.is_some() {
            apply_named_sender(db, &mut cfg, NamedLane::AutomationSubdomain, &ov).await;
        } else if let Some(name) = ov.from_name.as_deref() {
            cfg.from_name = Some(name.to_string());
        }
    }
    cfg
}

/// What recording one attempt did to the row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptRecord {
    Sent {
        message_id: Option<String>,
    },
    /// Withheld before any provider traffic: the destination can never receive the message, so no
    /// attempt was made and nothing will be retried (2026-11-22).
    Suppressed {
        attempts: i32,
    },
    /// Permanent failure — terminal, no further attempt.
    Failed {
        attempts: i32,
    },
    /// The deployment's mailer is stopped — the row stays queued, the pause is waited out, and no
    /// attempt is counted against `retry_count`.
    Deferred {
        resume_at: chrono::DateTime<chrono::Utc>,
    },
    /// Transient failure — requeued with backoff.
    Retrying {
        attempt: i32,
        max: i32,
        next_at: chrono::DateTime<chrono::Utc>,
    },
    /// Transient failure and out of attempts — terminal.
    GaveUp {
        attempts: i32,
    },
}

/// Persist the result of ONE delivery attempt against `outbound_messages`.
///
/// This is the only place the permanent/transient policy is applied, so the worker poll, the
/// UI "send" path and the automation actions all record the same way:
///   * success → `sent`, `sent_at`, the provider's `message_id` + `provider`, error cleared;
///   * permanent → `failed` on the first attempt, error prefixed `permanent:`;
///   * transient → `queued` again with `scheduled_at` = now + exponential backoff, until
///     `max_retries` attempts have been made, then `failed` with `transient: gave up after N`.
///
/// `retry_count` is incremented on every attempt, so a row can no longer sit at 0 while it is
/// being retried, and "gave up" can no longer look like "never tried".
pub async fn record_attempt(
    db: &PgPool,
    msg_id: Uuid,
    outcome: &DeliveryOutcome,
) -> Result<AttemptRecord, sqlx::Error> {
    if outcome.ok {
        sqlx::query(
            "UPDATE outbound_messages
                SET status = 'sent', sent_at = NOW(), error_message = NULL,
                    message_id = $2, provider = $3, scheduled_at = NULL
              WHERE id = $1",
        )
        .bind(msg_id)
        .bind(outcome.provider_message_id.as_deref())
        .bind(outcome.provider.as_deref())
        .execute(db)
        .await?;
        return Ok(AttemptRecord::Sent {
            message_id: outcome.provider_message_id.clone(),
        });
    }

    let counts: Option<(i32, i32)> = sqlx::query_as(
        // retry_count is NULLABLE with DEFAULT 0; the sibling position already COALESCEs
        // max_retries, and the value is arithmetic (attempts = retry_count + 1) (t_d6eeea96)
        "SELECT COALESCE(retry_count, 0), COALESCE(max_retries, 3) FROM outbound_messages WHERE id = $1",
    )
    .bind(msg_id)
    .fetch_optional(db)
    .await?;
    let (retry_count, max_retries) = counts.unwrap_or((0, 3));
    let attempts = retry_count + 1;
    let err = outcome
        .error
        .clone()
        .unwrap_or_else(|| "delivery failed with no error text".to_string());

    // WITHHELD, NOT FAILED (2026-11-22). The destination cannot receive the message, so no provider
    // was asked and no retry can help — the row says what actually happened (`suppressed`) and keeps
    // the reason, instead of blaming a carrier that was never contacted.
    if outcome.suppressed {
        sqlx::query(
            "UPDATE outbound_messages
                SET status = 'suppressed', error_message = $2, retry_count = $3, scheduled_at = NULL
              WHERE id = $1",
        )
        .bind(msg_id)
        .bind(&err)
        .bind(attempts)
        .execute(db)
        .await?;
        tracing::info!(msg = %msg_id, error = %err, "outbound message withheld: the destination cannot receive it");
        return Ok(AttemptRecord::Suppressed { attempts });
    }

    // PAUSED IS NOT FAILED (2026-11-26). Checked BEFORE the permanent/transient policy so a stop
    // can never consume an attempt or a message. The row keeps `status='queued'`, gets a later
    // `scheduled_at`, and its `retry_count` is untouched — so a 5-day pause costs a customer
    // nothing and the worker simply does not see the row until the pause is lifted.
    if outcome.paused {
        let resume_at = chrono::Utc::now() + chrono::Duration::minutes(PAUSE_DEFER_MINUTES);
        sqlx::query(
            "UPDATE outbound_messages
                SET status = 'queued', error_message = $2, scheduled_at = $3
              WHERE id = $1",
        )
        .bind(msg_id)
        .bind(format!("deferred: {err}"))
        .bind(resume_at)
        .execute(db)
        .await?;
        tracing::info!(
            msg = %msg_id,
            resume_at = %resume_at,
            "outbound message DEFERRED: this deployment's mailer is paused; the row stays queued and no attempt was counted"
        );
        return Ok(AttemptRecord::Deferred { resume_at });
    }

    if outcome.permanent || attempts >= max_retries {
        let message = if outcome.permanent {
            format!("permanent: {err}")
        } else {
            format!(
                "transient: gave up after {attempts} attempt(s) (max_retries {max_retries}): {err}"
            )
        };
        sqlx::query(
            "UPDATE outbound_messages
                SET status = 'failed', error_message = $2, retry_count = $3, scheduled_at = NULL
              WHERE id = $1",
        )
        .bind(msg_id)
        .bind(&message)
        .bind(attempts)
        .execute(db)
        .await?;
        tracing::error!(msg = %msg_id, error = %message, "outbound message FAILED (no further attempt)");
        return Ok(if outcome.permanent {
            AttemptRecord::Failed { attempts }
        } else {
            AttemptRecord::GaveUp { attempts }
        });
    }

    let next_at = chrono::Utc::now() + chrono::Duration::minutes(backoff_minutes(attempts));
    let message = format!("transient (attempt {attempts}/{max_retries}): {err}");
    sqlx::query(
        "UPDATE outbound_messages
            SET status = 'queued', error_message = $2, retry_count = $3, scheduled_at = $4
          WHERE id = $1",
    )
    .bind(msg_id)
    .bind(&message)
    .bind(attempts)
    .bind(next_at)
    .execute(db)
    .await?;
    tracing::warn!(msg = %msg_id, retry_at = %next_at, error = %message, "outbound message will be retried");
    Ok(AttemptRecord::Retrying {
        attempt: attempts,
        max: max_retries,
        next_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn platform() -> PlatformMail {
        PlatformMail {
            url: "https://api.mailgun.net/v3/mail.coreswiftcrm.com/messages".to_string(),
            api_key: "key-platform".to_string(),
            from: "CoreSwift CRM <noreply@mail.coreswiftcrm.com>".to_string(),
        }
    }

    /// A `DeliveryConfig` for one email destination with **no transport configured**. The only way
    /// `deliver_email` can answer one of these without attempting a send is by refusing at a guard,
    /// so this is how a test proves a guard fires BEFORE transport selection (nothing can reach a
    /// relay) instead of merely producing a "nothing is configured" error afterwards.
    fn email_cfg(to: &str) -> DeliveryConfig {
        DeliveryConfig {
            tenant_id: Uuid::nil(),
            msg_id: Uuid::new_v4(),
            channel: "email".to_string(),
            to: to.to_string(),
            subject: Some("Welcome to CoreSwift CRM!".to_string()),
            body: "body".to_string(),
            is_html: false,
            html: None,
            email_provider: "mailgun".to_string(),
            sms_provider: "telnyx".to_string(),
            transport: TransportSource::Platform,
            byok_source: None,
            mailgun_url: None,
            reply_to: None,
            mailgun_domain: None,
            mailgun_api_key: None,
            telnyx_api_key: None,
            smtp_host: None,
            smtp_port: None,
            smtp_username: None,
            smtp_password: None,
            smtp_tls: true,
            from_email: None,
            from_name: None,
            refusal: None,
            whatsapp_phone_number_id: None,
            whatsapp_api_token: None,
        }
    }

    /// kanban t_198daf74 — the `from` parameter the provider actually receives, for a campaign or a
    /// list that named its own sender. Pinned as a string because this is the exact value that lands
    /// in `params["from"]` on the Mailgun form.
    #[test]
    fn the_mailgun_from_parameter_carries_the_named_sender() {
        let mut cfg = email_cfg("dana@example.invalid");
        cfg.from_email = Some("david@bocaluxeledger.com".to_string());
        cfg.from_name = Some("David Giraudy, Publisher, Boca Luxe Ledger".to_string());
        assert_eq!(
            mailgun_from_param(&cfg),
            "David Giraudy, Publisher, Boca Luxe Ledger <david@bocaluxeledger.com>"
        );
        // No display name: the bare address, exactly as an ordinary workspace message.
        cfg.from_name = None;
        assert_eq!(mailgun_from_param(&cfg), "david@bocaluxeledger.com");
    }

    /// kanban t_ac5aac89 — the ownership question layer 2 asks is "does this workspace hold the
    /// DEPLOYMENT's own sending domain". It must compare against both spellings a Private Email row
    /// can carry (`coreswiftcrm.com`, `mail.coreswiftcrm.com`) and must not fire for another product's
    /// domain (the bug: `missedcallrespondr.com` was picked because it was the newest row).
    #[test]
    fn the_deployment_identity_is_the_platform_from_domain_in_both_spellings() {
        let (root, full) = platform_identity_domains(Some(
            "CoreSwift CRM Help Desk <no-reply@mail.coreswiftcrm.com>",
        ))
        .expect("a platform From names its domain");
        assert_eq!(root, "coreswiftcrm.com");
        assert_eq!(full, "mail.coreswiftcrm.com");

        // No `mail.` label → both are the same name; no stripping cascade.
        let (root, full) =
            platform_identity_domains(Some("no-reply@coreswiftcrm.com")).expect("plain domain");
        assert_eq!(
            (root.as_str(), full.as_str()),
            ("coreswiftcrm.com", "coreswiftcrm.com")
        );

        // A workspace's own product domains are NOT the deployment's identity.
        for other in [
            "missedcallrespondr.com",
            "incentiveswift.com",
            "swiftsoftware.net",
        ] {
            assert_ne!(root, other);
            assert_ne!(full, other);
        }

        // A From with no usable domain resolves nothing (never a guess).
        assert!(platform_identity_domains(None).is_none());
        assert!(platform_identity_domains(Some("no-reply@localhost")).is_none());
    }

    /// kanban t_12a8d509 — the operational half of the harness suppression. The credentials door
    /// stops an ordinary signup from QUEUEING one of these; this arm is what stops a row that was
    /// queued by any other path (nine other insert sites, the worker's retry poll, a manual send).
    /// It must answer before a transport is chosen, so no provider is ever handed the message.
    #[tokio::test]
    async fn a_fleet_harness_destination_never_reaches_a_transport() {
        // The addresses this app's own probes mint (measured off mail.coreswiftcrm.com) plus the
        // standing tenancy canary's two probe users, read out of the live tenants table. None of
        // these is RFC-reserved, so the HARNESS arm is the one that must answer.
        for addr in [
            "csproof-1791578449@swiftsoftware.dev",
            "probe-canary-a@swiftsoftware.dev",
            "zzprobe-profile-1791480727@swiftsoftware.net",
            "x@mail.swiftsoftware.dev",
            // The app's DISPLAY support address (kanban t_6a779fb6) sits on the fleet's own
            // harness domain — the address customers are told to write to is
            // `support@swiftsoftware.net` because `coreswiftcrm.com` publishes no MX. It is only
            // ever a footer/From a customer's own mail client writes to; if any code ever queued a
            // message TO it, this arm must keep it off a relay like any other probe destination.
            "support@swiftsoftware.net",
        ] {
            let outcome = deliver_email(&email_cfg(addr), &[]).await;
            assert!(outcome.permanent && !outcome.ok, "{addr}");
            assert!(
                outcome.provider.is_none() && outcome.provider_message_id.is_none(),
                "{addr} must not claim a provider accepted it"
            );
            let msg = outcome.error.expect("a refusal always carries its reason");
            assert!(
                msg.contains(addr),
                "the reason must name the address: {msg}"
            );
            assert!(msg.contains("harness"), "{msg}");
            // NOT the "no Mailgun domain/key" answer — that would mean the guard did not fire and
            // the message simply fell through to an unconfigured transport.
            assert!(
                !msg.contains(NOT_CONFIGURED_PREFIX),
                "{addr} must be refused by the guard, not by transport selection: {msg}"
            );
        }
    }

    /// The fleet's own `swiftsoftware.local` identity is on the harness list, but the NEIGHBOURING
    /// reserved arm answers it first (the bare `.local` TLD is RFC 6761) and keeps its own wording
    /// and its own pinned test. This asserts the ordering the two arms actually have — permanent,
    /// before any transport, either way — and names which arm spoke, so a change that silently
    /// swapped the order would be visible here.
    #[tokio::test]
    async fn a_local_harness_address_is_refused_by_the_neighbouring_arm_first() {
        let outcome = deliver_email(&email_cfg("x@swiftsoftware.local"), &[]).await;
        assert!(outcome.permanent && !outcome.ok);
        assert!(outcome.provider.is_none());
        let msg = outcome.error.expect("a refusal always carries its reason");
        assert!(
            msg.contains("RFC 2606"),
            "the reserved arm answers .local first and must keep its wording: {msg}"
        );
    }

    #[tokio::test]
    async fn a_real_destination_still_reaches_transport_selection() {
        // The owner's proof inbox (the address the fleet's mail-delivery watchdog sends to every
        // run) and the t_193e2259 proof row: none of these is the harness class, and all of them
        // must still fall through to the transport. Getting NOT_CONFIGURED here is the proof the
        // guard did NOT fire. The app's own DISPLAY support address used to be listed here; since
        // kanban t_6a779fb6 it sits on the fleet's own harness domain (see the test above), because
        // `coreswiftcrm.com` publishes no MX and could never receive.
        for addr in [
            "swiftsoftware143@yahoo.com",
            "certifiedtb143@yahoo.com",
            // An address on THIS deployment's own root domain is suppressed before transport
            // selection (the own-domain guard, 2026-12-08) — it can only hard-bounce and that bounce
            // is charged to the same sending domain every customer mail leaves from. A REAL
            // destination on someone else's domain is what proves the guard did not fire here.
            "hello@acme-example.net",
            "t193-delivery-proof@acme-example.net",
            "a@test.com",
        ] {
            let outcome = deliver_email(&email_cfg(addr), &[]).await;
            let msg = outcome.error.unwrap_or_default();
            assert!(
                msg.contains(NOT_CONFIGURED_PREFIX),
                "{addr} must fall through to transport selection, got: {msg}"
            );
        }
    }

    #[test]
    fn tenant_byok_with_both_halves_wins_over_the_platform() {
        let r = resolve_email(
            Some("mail.tenant.example".to_string()),
            Some("key-tenant".to_string()),
            Some("hello@tenant.example".to_string()),
            Some(platform()),
        );
        assert_eq!(r.transport, TransportSource::Tenant);
        assert_eq!(
            r.url.as_deref(),
            Some("https://api.mailgun.net/v3/mail.tenant.example/messages")
        );
        assert_eq!(r.api_key.as_deref(), Some("key-tenant"));
        // The tenant's own domain is signable, so its own From is used and nothing is redirected.
        assert_eq!(r.from.as_deref(), Some("hello@tenant.example"));
        assert_eq!(r.reply_to, None);
    }

    #[test]
    fn no_tenant_config_falls_back_to_the_platform_transport() {
        let r = resolve_email(
            None,
            None,
            Some("hello@tenant.example".to_string()),
            Some(platform()),
        );
        assert_eq!(r.transport, TransportSource::Platform);
        assert_eq!(
            r.url.as_deref(),
            Some("https://api.mailgun.net/v3/mail.coreswiftcrm.com/messages")
        );
        // From must be the signable platform address; the workspace keeps the replies.
        assert_eq!(
            r.from.as_deref(),
            Some("CoreSwift CRM <noreply@mail.coreswiftcrm.com>")
        );
        assert_eq!(r.reply_to.as_deref(), Some("hello@tenant.example"));
    }

    #[test]
    fn half_a_byok_pair_is_not_used_and_falls_through() {
        // domain but no key
        let r = resolve_email(
            Some("mail.tenant.example".to_string()),
            None,
            None,
            Some(platform()),
        );
        assert_eq!(r.transport, TransportSource::Platform);
        // key but no domain
        let r = resolve_email(None, Some("key-tenant".to_string()), None, Some(platform()));
        assert_eq!(r.transport, TransportSource::Platform);
    }

    #[test]
    fn nothing_configured_resolves_to_no_transport_at_all() {
        let r = resolve_email(None, None, None, None);
        assert_eq!(r.transport, TransportSource::None);
        assert!(r.url.is_none() && r.api_key.is_none());
        // and the delivery attempt then fails permanently, naming the problem
        let o = DeliveryOutcome::permanent(format!("{NOT_CONFIGURED_PREFIX}: nothing configured"));
        assert!(o.permanent && !o.ok);
        assert!(o.error.unwrap().starts_with(NOT_CONFIGURED_PREFIX));
    }

    #[test]
    fn only_5xx_rate_limits_and_timeouts_are_worth_a_retry() {
        for s in [408u16, 425, 429, 500, 502, 503, 504] {
            assert!(retryable_status(s), "{s} should be retryable");
        }
        for s in [200u16, 201, 400, 401, 402, 403, 404, 405, 415, 422] {
            assert!(!retryable_status(s), "{s} should be permanent");
        }
    }

    #[test]
    fn backoff_grows_then_caps() {
        assert_eq!(backoff_minutes(1), 2);
        assert_eq!(backoff_minutes(2), 4);
        assert_eq!(backoff_minutes(3), 8);
        assert_eq!(backoff_minutes(6), 60);
        assert_eq!(backoff_minutes(9), 60);
        assert_eq!(backoff_minutes(0), 2);
    }

    /// The automation lane's name is a DECISION, not an accident: `mg.<domain>`. A change to the
    /// prefix must be deliberate, because every guide and the live send path name it (t_044d5d62).
    #[test]
    fn the_automation_lane_is_mg_dot_the_main_domain() {
        assert_eq!(automation_subdomain("acme.com"), "mg.acme.com");
        assert_eq!(
            automation_subdomain("swiftsoftware.net"),
            "mg.swiftsoftware.net"
        );
        // The base is a bare DNS name: no scheme, no trailing dot, no surrounding whitespace.
        assert_eq!(automation_subdomain("  acme.com  "), "mg.acme.com");
        assert_eq!(automation_subdomain("acme.com."), "mg.acme.com");
    }

    /// The account's CHOSEN automation host wins over the derived `mg.<base>`, and the fallback is
    /// unchanged when nothing was chosen (kanban t_a2ab1697).
    #[test]
    fn a_chosen_automation_host_wins_and_unset_falls_back_to_mg() {
        // David's choice for the ZaarHub workspace: send.zaarhub.com, never mg.zaarhub.com.
        assert_eq!(
            automation_sending_domain(Some("send.zaarhub.com"), "zaarhub.com"),
            "send.zaarhub.com"
        );
        // Nothing chosen: the derived default the other live fleet domains send from.
        assert_eq!(
            automation_sending_domain(None, "zaarhub.com"),
            "mg.zaarhub.com"
        );
        assert_eq!(
            automation_sending_domain(None, "swiftsoftware.net"),
            "mg.swiftsoftware.net"
        );
        // A chosen host belongs to ONE base: a campaign whose own From sits on another verified
        // domain keeps that domain's mg.<base> lane.
        assert_eq!(
            automation_sending_domain(Some("send.zaarhub.com"), "xridedrivers.com"),
            "mg.xridedrivers.com"
        );
        // Case, whitespace and trailing dot normalise; a host outside the base is ignored.
        assert_eq!(
            automation_sending_domain(Some(" Send.ZaarHub.com. "), "zaarhub.com"),
            "send.zaarhub.com"
        );
        assert_eq!(
            automation_sending_domain(Some("notzaarhub.com"), "zaarhub.com"),
            "mg.zaarhub.com"
        );
    }

    /// A chosen host's base is the claimed domain it sits on, so the credential and reply-to
    /// lookups still resolve the account's own domain (kanban t_a2ab1697).
    #[test]
    fn the_automation_base_of_a_chosen_host_is_the_claimed_domain_it_sits_on() {
        let claimed = vec!["zaarhub.com".to_string(), "palmbaypulse.com".to_string()];
        assert_eq!(
            automation_base_of("send.zaarhub.com", &claimed),
            "zaarhub.com"
        );
        assert_eq!(
            automation_base_of("mg.zaarhub.com", &claimed),
            "zaarhub.com"
        );
        assert_eq!(
            automation_base_of("mg.xridedrivers.com", &claimed),
            "xridedrivers.com"
        );
        assert_eq!(automation_base_of("mg.acme.com", &[]), "acme.com");
        // Longest claimed match wins: a lane under a claimed subdomain names that subdomain.
        assert_eq!(
            automation_base_of(
                "send.sub.zaarhub.com",
                &["zaarhub.com".to_string(), "sub.zaarhub.com".to_string()]
            ),
            "sub.zaarhub.com"
        );
        assert_eq!(
            automation_base_match("mg.acme.com", &[]),
            Option::<String>::None
        );
    }

    #[test]
    fn outcomes_carry_their_own_classification() {
        let s = DeliveryOutcome::sent("mailgun", Some("<id@mail.coreswiftcrm.com>".to_string()));
        assert!(s.ok && !s.permanent && s.error.is_none());
        assert_eq!(s.provider.as_deref(), Some("mailgun"));
        let t = DeliveryOutcome::transient("connection reset");
        assert!(!t.ok && !t.permanent);
        let p = DeliveryOutcome::permanent("Mailgun returned 401");
        assert!(!p.ok && p.permanent);
    }

    #[test]
    fn provider_bodies_are_bounded_before_they_reach_a_log_line() {
        let long = format!("line one\nline two {}", "x".repeat(500));
        let s = snippet(&long);
        assert_eq!(s.chars().count(), 200);
        assert!(!s.contains('\n'));
    }

    /// A workspace's own verified domain, as the Private Email store resolves it.
    fn private_byok(domain: &str, region: Option<&str>) -> ByokMailgun {
        ByokMailgun::new(
            Some(domain.to_string()),
            Some("key-private".to_string()),
            None,
            region.map(|r| r.to_string()),
            ByokSource::PrivateEmail,
        )
        .expect("both halves present")
    }

    #[test]
    fn a_verified_private_email_domain_carries_the_mail_when_the_settings_are_empty() {
        let r = resolve_email_byok(private_byok("mail.tenant.example", Some("us")), None);
        assert_eq!(r.transport, TransportSource::Tenant);
        assert_eq!(
            r.url.as_deref(),
            Some("https://api.mailgun.net/v3/mail.tenant.example/messages")
        );
        assert_eq!(r.api_key.as_deref(), Some("key-private"));
        // Its own domain is the one Mailgun signs for; the platform's From would DMARC-fail here.
        assert_eq!(r.from.as_deref(), Some("noreply@mail.tenant.example"));
        assert_eq!(r.reply_to, None);
    }

    #[test]
    fn the_private_email_layer_is_the_second_choice_never_the_first() {
        let settings = ByokMailgun::new(
            Some("mail.settings.example".to_string()),
            Some("key-settings".to_string()),
            None,
            None,
            ByokSource::Settings,
        )
        .expect("both halves present");
        let private = private_byok("mail.private.example", None);
        assert_eq!(
            pick_byok(Some(settings), Some(private.clone()))
                .unwrap()
                .source,
            ByokSource::Settings
        );
        assert_eq!(
            pick_byok(None, Some(private)).unwrap().source,
            ByokSource::PrivateEmail
        );
        assert!(pick_byok(None, None).is_none());
    }

    #[test]
    fn half_an_identity_is_not_an_identity_in_either_store() {
        let mk = |d: Option<&str>, k: Option<&str>| {
            ByokMailgun::new(
                d.map(|s| s.to_string()),
                k.map(|s| s.to_string()),
                None,
                None,
                ByokSource::PrivateEmail,
            )
        };
        assert!(mk(Some("mail.x.example"), None).is_none());
        assert!(mk(None, Some("key")).is_none());
        assert!(mk(Some("   "), Some("key")).is_none());
        assert!(mk(Some("mail.x.example"), Some("")).is_none());
        assert!(mk(Some("mail.x.example"), Some("key")).is_some());
    }

    #[test]
    fn the_workspace_from_is_used_on_its_own_domain_and_the_region_is_honoured() {
        let r = resolve_email_byok(
            private_byok("mail.tenant.example", None),
            Some("hello@tenant.example".to_string()),
        );
        assert_eq!(r.from.as_deref(), Some("hello@tenant.example"));
        // An EU-region row must not be posted to the US endpoint.
        assert_eq!(
            mailgun_endpoint("mail.tenant.example", Some("eu")),
            "https://api.eu.mailgun.net/v3/mail.tenant.example/messages"
        );
        assert_eq!(
            mailgun_endpoint("mail.tenant.example", Some("US")),
            "https://api.mailgun.net/v3/mail.tenant.example/messages"
        );
        assert_eq!(
            mailgun_endpoint("mail.tenant.example", None),
            "https://api.mailgun.net/v3/mail.tenant.example/messages"
        );
    }

    #[test]
    fn the_transport_payload_never_carries_a_key() {
        let shown = private_byok("mail.tenant.example", None).display();
        let v = email_transport_status(Some(&shown));
        assert_eq!(v["source"], "tenant");
        assert_eq!(v["byok_source"], "private_email_domains");
        assert_eq!(v["domain"], "mail.tenant.example");
        assert_eq!(v["from"], "noreply@mail.tenant.example");
        assert_eq!(v["configured"], true);
        assert!(v.get("api_key").is_none());
        assert!(!v.to_string().contains("key-private"));
    }

    #[test]
    fn a_reserved_destination_is_refused_instead_of_bounced() {
        // Every shape the harnesses (and a customer's typo) actually produce: measured on live
        // 2026-09-22 the offenders were probe.invalid, example.com, test.local, example.invalid.
        for addr in [
            "csdup-a-195612@probe.invalid",
            "handset-1790122578@example.com",
            "sub@deeper.example.com", // a subdomain of a reserved name cannot exist either
            "someone@example.org",
            "someone@example.net",
            "a@test.local",
            "a@t.local",
            "a@example.invalid",
            "a@something.test",
            "a@anything.example",
            "root@localhost",
            "a@EXAMPLE.COM",  // case-insensitive
            "a@example.com.", // fully-qualified trailing root dot
            "Name <a@example.com>",
        ] {
            let refusal = refuse_reserved_destination(addr)
                .unwrap_or_else(|| panic!("{addr} must be refused, not dispatched"));
            assert!(refusal.permanent && !refusal.ok, "{addr}");
            assert!(
                refusal.suppressed,
                "{addr} must be recorded `suppressed`, not `failed`: no provider was asked"
            );
            assert!(
                refusal.provider.is_none() && refusal.provider_message_id.is_none(),
                "{addr} must not claim a provider accepted it"
            );
            let msg = refusal.error.expect("a refusal always carries its reason");
            assert!(
                msg.contains(addr),
                "the reason must name the address: {msg}"
            );
            assert!(msg.contains("cannot exist"), "{msg}");
            assert!(
                msg.contains("RFC 2606"),
                "the reason must cite the rule: {msg}"
            );
        }
        // The reserved set is exactly the RFC 2606 / 6761 names, so the domain of the reserved
        // lookup is inspectable on its own.
        assert_eq!(
            reserved_domain("a@example.com").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            reserved_domain("a@x.example.invalid").as_deref(),
            Some("x.example.invalid")
        );
    }

    #[test]
    fn a_gate_refusal_stores_suppressed_only_for_an_unreachable_address() {
        // MEASURED LIVE 2026-12-10 23:20 EST on binary 0f344b4: the pre-provider placeholder refusal
        // (mail_compliance::gate) stored the outbound row `failed` while its own sentence began
        // "suppressed for this account", so a campaign probe to @example.invalid became a delivery
        // failure on the workspace's panel. The gate now says WHICH kind of block it is.
        let unreachable = gate_refusal(
            "buyer@example.invalid is a placeholder address — nothing can receive it, so it would bounce",
            true,
        );
        assert!(
            unreachable.suppressed,
            "an address that cannot receive must be recorded `suppressed`, never `failed`"
        );
        assert!(unreachable.permanent && !unreachable.ok && !unreachable.paused);
        assert!(unreachable.provider.is_none());

        let opted_out = gate_refusal(
            "address suppressed for this account on the provider's own evidence",
            false,
        );
        assert!(
            !opted_out.suppressed,
            "a customer suppression is a real delivery record, not an undeliverable row"
        );
        assert!(opted_out.permanent && !opted_out.ok);
        assert!(opted_out
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("suppressed for this account"));
    }

    #[test]
    fn a_destination_on_this_deployments_own_domain_is_never_dispatched() {
        // MEASURED 2026-12-09 (live, mail.coreswiftcrm.com events): seven probe bookings to invented
        // addresses at the app's own root domain were dispatched and hard-bounced 550 5.0.1, all
        // charged to the sending domain every customer's mail leaves from.
        const FROM: Option<&str> = Some("CoreSwift CRM Help Desk <no-reply@mail.coreswiftcrm.com>");
        assert_eq!(
            own_mail_domain(FROM).as_deref(),
            Some("coreswiftcrm.com"),
            "the sending subdomain's root is the domain a bounce is charged to"
        );
        for addr in [
            "lead.contract.qa.1796734710@coreswiftcrm.com",
            "someone@mail.coreswiftcrm.com",
            "Someone@CoreSwiftCRM.com",
            "a@eu.coreswiftcrm.com",
        ] {
            let refusal = refuse_own_domain_destination_with(addr, FROM)
                .unwrap_or_else(|| panic!("{addr} must be refused, not dispatched"));
            assert!(refusal.permanent && !refusal.ok, "{addr}");
            assert!(
                refusal.suppressed,
                "{addr} must be recorded suppressed: no provider was asked"
            );
            let msg = refusal.error.expect("a refusal always carries its reason");
            assert!(
                msg.contains(addr) && msg.contains("coreswiftcrm.com"),
                "{msg}"
            );
        }
        // A real customer address, and a domain that merely ENDS with our letters, are untouched.
        for addr in [
            "customer@albert-tire.com",
            "someone@notcoreswiftcrm.com",
            "someone@coreswiftcrm.com.example.invalid",
        ] {
            assert!(
                refuse_own_domain_destination_with(addr, FROM).is_none(),
                "{addr} must still be dispatched (the reserved arm owns .invalid, not this one)"
            );
        }
        // No configured From identity means no opinion — the arm stays inert rather than guessing.
        assert!(refuse_own_domain_destination_with("a@coreswiftcrm.com", None).is_none());
    }

    #[test]
    fn a_harness_shaped_local_part_is_never_dispatched() {
        // MEASURED 2026-12-02 (live, before this arm existed): eleven sends in five minutes to this
        // exact shape, on a domain no harness list carries. The stem sits at a token boundary after
        // a leading `owner.`, so a start-only prefix rule cannot see it — and the domain is not
        // RFC-reserved, so the neighbouring arm does not refuse it either.
        let measured = "owner.zzprobe-growth.a0d3ff@northwind-robotics.com";
        assert!(
            refuse_reserved_destination(measured).is_none(),
            "the reserved arm alone does not see this address — the harness stem arm is what must"
        );
        assert_eq!(
            crate::security::probe_addr::harness_mail_stem(measured),
            Some("zzprobe")
        );
        // Other real-world harness shapes, and the boundaries that must stay people.
        for (addr, stem) in [
            ("probe-1794477000@some-business.com", "probe-"),
            ("canary-abc@albert-tire.com", "canary-"),
            ("bounce+deliverability@realco.com", "bounce+"),
            ("bcprobe3a@coreswiftcrm.com", "bcprobe"),
            ("captureaudit3a5840@coreswiftcrm.com", "captureaudit"),
        ] {
            assert_eq!(
                crate::security::probe_addr::harness_mail_stem(addr),
                Some(stem),
                "{addr} must be refused as machinery"
            );
        }
        for addr in [
            "owner@albert-tire.com",
            "dana.buyer@coreswiftcrm.com",
            "david@swiftsoftware.net",
            "zzhang@company.com",
            "myprobelead@company.com",
            // An address on THIS deployment's own root domain is suppressed before transport
            // selection (the own-domain guard, 2026-12-08) — it can only hard-bounce and that bounce
            // is charged to the same sending domain every customer mail leaves from. A REAL
            // destination on someone else's domain is what proves the guard did not fire here.
            "hello@acme-example.net",
        ] {
            assert_eq!(
                crate::security::probe_addr::harness_mail_stem(addr),
                None,
                "{addr} is a person's mailbox and must still be dispatched"
            );
        }
    }

    #[test]
    fn a_real_destination_is_still_dispatched() {
        for addr in [
            // the t_193e2259 proof row: this one must keep reaching Mailgun
            "t193-delivery-proof@acme-example.net",
            "swiftsoftware143+dupfix@yahoo.com",
            // An address on THIS deployment's own root domain is suppressed before transport
            // selection (the own-domain guard, 2026-12-08) — it can only hard-bounce and that bounce
            // is charged to the same sending domain every customer mail leaves from. A REAL
            // destination on someone else's domain is what proves the guard did not fire here.
            "hello@acme-example.net",
            // a name that merely *starts* with the reserved word is a real domain
            "a@examplecorp.com",
            "a@myexample.com",
            "a@notexample.org",
            "a@localhost.co",
            // test.com is a REAL registered domain (not RFC 2606): a false refusal here would
            // block a legitimate customer, so it stays deliverable even though a harness used it.
            "a@test.com",
            "a@localmail.com",
        ] {
            assert!(
                refuse_reserved_destination(addr).is_none(),
                "{addr} is not RFC-reserved and must still be dispatched"
            );
        }
    }
    // ── THE ACCOUNT'S OWN MAIL SERVER (kanban B208) ────────────────────────────────────────────────
    // Proves the `smtp_relay` arm reaches a REAL SMTP server and hands it the message. The sink is a
    // socket this test owns on 127.0.0.1, so nothing leaves the box and no credential is involved.
    // EMAIL_SENDING_PAUSED is unset for this test only, in this process: the deployment's own value is
    // never touched.
    /// A local SMTP sink on 127.0.0.1 that records every accepted message body. Returns the port and
    /// a receiver; accepts connections in a loop so one sink serves several sends in a test.
    fn spawn_smtp_sink() -> (u16, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind sink");
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = match stream {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let mut writer = match stream.try_clone() {
                    Ok(w) => w,
                    Err(_) => continue,
                };
                let _ = writer.write_all(b"220 sink ESMTP\r\n");
                let mut reader = std::io::BufReader::new(stream);
                let mut in_data = false;
                let mut body = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
                    if in_data {
                        if trimmed == "." {
                            let _ = writer.write_all(b"250 OK queued\r\n");
                            let _ = tx.send(body.clone());
                            in_data = false;
                            continue;
                        }
                        body.push_str(&trimmed);
                        body.push('\n');
                        continue;
                    }
                    let upper = trimmed.to_ascii_uppercase();
                    if upper.starts_with("EHLO") || upper.starts_with("HELO") {
                        let _ =
                            writer.write_all(b"250-sink\r\n250-AUTH PLAIN LOGIN\r\n250 HELP\r\n");
                    } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") {
                        let _ = writer.write_all(b"250 OK\r\n");
                    } else if upper.starts_with("AUTH") || upper == "*" {
                        // Accept whatever the client offers: this sink is only here to receive the body.
                        let _ = writer.write_all(b"235 2.7.0 authentication succeeded\r\n");
                    } else if upper.starts_with("DATA") {
                        let _ = writer.write_all(b"354 go ahead\r\n");
                        in_data = true;
                    } else if upper.starts_with("QUIT") {
                        let _ = writer.write_all(b"221 bye\r\n");
                        break;
                    } else {
                        let _ = writer.write_all(b"250 OK\r\n");
                    }
                }
            }
        });
        (port, rx)
    }

    #[tokio::test]
    async fn own_smtp_relay_delivers_to_the_customers_server() {
        let (port, rx) = spawn_smtp_sink();

        let previous = std::env::var("EMAIL_SENDING_PAUSED").ok();
        std::env::remove_var("EMAIL_SENDING_PAUSED");

        let mut cfg = email_cfg("buyer@acme-example.net");
        cfg.email_provider = "smtp_relay".to_string();
        cfg.smtp_host = Some("127.0.0.1".to_string());
        cfg.smtp_port = Some(port);
        cfg.smtp_username = Some("relay-user".to_string());
        cfg.smtp_password = Some("relay-pass".to_string());
        cfg.smtp_tls = false;
        cfg.from_email = Some("noreply@xridedrivers.com".to_string());
        cfg.mailgun_domain = Some("mg.xridedrivers.com".to_string());
        cfg.subject = Some("Relay proof".to_string());
        cfg.body = "This message took the account own mail server.".to_string();

        let outcome = deliver_email(&cfg, &[]).await;

        if let Some(prev) = previous {
            std::env::set_var("EMAIL_SENDING_PAUSED", prev);
        }

        assert!(
            outcome.ok,
            "the own-relay arm must deliver, got: {:?}",
            outcome.error
        );
        assert_eq!(outcome.provider.as_deref(), Some("smtp_relay"));
        let received = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|_| String::new());
        assert!(
            received.contains("took the account own mail server"),
            "the customer server never received the body; got: {received}"
        );
        assert!(
            received.contains("noreply@xridedrivers.com"),
            "the From was not the account own address"
        );
        // B219 CONTROL ARM: no opt-out URL was supplied, so this message is not opt-out class and
        // must carry NO one-click header. A blanket header would put an unsubscribe link on a
        // receipt, which is the opposite mistake.
        assert!(
            !received.to_ascii_lowercase().contains("list-unsubscribe"),
            "a message with no opt-out URL must not carry List-Unsubscribe; got: {received}"
        );
    }

    /// B219: the account's own mail server carries the SAME one-click unsubscribe headers as the
    /// Mailgun arm. Measured before this: the compliance gate built the signed URL, the footer
    /// carried it visibly, and this arm dropped the header — so a customer on their own relay was
    /// the one class with no one-click button in Gmail/Yahoo.
    #[tokio::test]
    async fn own_smtp_relay_carries_the_one_click_unsubscribe_headers() {
        let (port, rx) = spawn_smtp_sink();

        let previous = std::env::var("EMAIL_SENDING_PAUSED").ok();
        std::env::remove_var("EMAIL_SENDING_PAUSED");

        let mut cfg = email_cfg("buyer@acme-example.net");
        cfg.email_provider = "smtp_relay".to_string();
        cfg.smtp_host = Some("127.0.0.1".to_string());
        cfg.smtp_port = Some(port);
        cfg.smtp_username = Some("relay-user".to_string());
        cfg.smtp_password = Some("relay-pass".to_string());
        cfg.smtp_tls = false;
        cfg.from_email = Some("noreply@xridedrivers.com".to_string());
        cfg.mailgun_domain = Some("mg.xridedrivers.com".to_string());
        cfg.subject = Some("Opt-out header proof".to_string());
        cfg.body = "This campaign message took the account own mail server.".to_string();

        // The gate names its headers Mailgun-style; the arm must translate, not forward the name.
        let headers = vec![
            (
                "h:List-Unsubscribe".to_string(),
                "<https://app.coreswiftcrm.com/u/abc123>".to_string(),
            ),
            (
                "h:List-Unsubscribe-Post".to_string(),
                "List-Unsubscribe=One-Click".to_string(),
            ),
        ];
        let outcome = deliver_email(&cfg, &headers).await;

        if let Some(prev) = previous {
            std::env::set_var("EMAIL_SENDING_PAUSED", prev);
        }

        assert!(
            outcome.ok,
            "the own-relay arm must deliver, got: {:?}",
            outcome.error
        );
        let received = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|_| String::new());
        let lower = received.to_ascii_lowercase();
        assert!(
            lower.contains("list-unsubscribe: <https://app.coreswiftcrm.com/u/abc123>"),
            "the one-click header did not reach the customer's server; got: {received}"
        );
        assert!(
            lower.contains("list-unsubscribe-post: list-unsubscribe=one-click"),
            "RFC 8058 one-click post header missing; got: {received}"
        );
        // The gate's value already carries angle brackets; a second pair would make an unusable URL.
        assert!(
            !received.contains("<<"),
            "the unsubscribe URL was double-wrapped; got: {received}"
        );
    }

    /// A relay with no host must be REFUSED with the app's not-configured marker, never silently
    /// fall back onto Mailgun — that fallback would send a customer's automation mail on an identity
    /// they did not choose.
    #[tokio::test]
    async fn own_smtp_relay_without_a_host_is_refused_not_fallen_back() {
        let previous = std::env::var("EMAIL_SENDING_PAUSED").ok();
        std::env::remove_var("EMAIL_SENDING_PAUSED");
        let mut cfg = email_cfg("buyer@acme-example.net");
        cfg.email_provider = "smtp_relay".to_string();
        cfg.smtp_host = None;
        cfg.mailgun_url = Some("https://api.mailgun.net/v3/example.invalid/messages".to_string());
        cfg.mailgun_api_key = Some("invented".to_string());
        let outcome = deliver_email(&cfg, &[]).await;
        if let Some(prev) = previous {
            std::env::set_var("EMAIL_SENDING_PAUSED", prev);
        }
        assert!(!outcome.ok);
        assert!(outcome.permanent);
        let err = outcome.error.unwrap_or_default();
        assert!(
            err.contains("no SMTP host is set"),
            "the refusal must name the missing host, got: {err}"
        );
    }
}

#[cfg(test)]
mod mailgun_domain_state_tests {
    use super::mailgun_domain_body_is_active;
    use serde_json::json;

    /// The bodies Mailgun actually answers (measured 2026-12-26): v4/v3 domain objects carry
    /// `domain.state`; a missing domain answers a message only, never a state.
    #[test]
    fn only_an_active_domain_reads_ready() {
        assert!(mailgun_domain_body_is_active(&json!({
            "domain": {"name": "send.zaarhub.com", "state": "active"}
        })));
        assert!(mailgun_domain_body_is_active(&json!({
            "domain": {"name": "mg.swiftsoftware.net", "state": "ACTIVE"}
        })));
        assert!(!mailgun_domain_body_is_active(&json!({
            "domain": {"name": "mg.example.invalid", "state": "unverified"}
        })));
        assert!(!mailgun_domain_body_is_active(
            &json!({"message": "Domain not found"})
        ));
        assert!(!mailgun_domain_body_is_active(&json!({})));
    }
}
