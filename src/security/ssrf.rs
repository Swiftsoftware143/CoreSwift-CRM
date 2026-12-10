//! SSRF-safe outbound HTTP — ARCHITECTURE.md S7 (card t_2d83618d, M3).
//!
//! VENDORED TWIN: this file follows the fleet Phase-0 chassis (ADASwift/missedcallrespondr). If a
//! rule changes here it changes there too — the guard in scripts/arch/arch-gate.sh checks the shape.
//!
//! THE CLASS. Outbound URLs in this app are either tenant-supplied (`webhook_endpoints.url`,
//! `app_connections.credentials->>base_url`, `integration_targets`) or provider-configured.
//! `reqwest::Client::new()` follows redirects and resolves DNS itself, so a stored
//! `https://attacker.example/` that answers `302 -> http://169.254.169.254/` — or a name that
//! rebinds to a private address between check and connect — makes the app an oracle for the cloud
//! metadata service and the loopback network. Measured at Stage 1: zero occurrences of any private
//! address check in `src/`, and `webhook_endpoints.url` accepted plain `http`.
//!
//! TWO DOORS, DELIBERATELY SEPARATE:
//!   * [`check_url`] / [`pinned_client`] / [`post_json`] — TENANT-FACING destinations. HTTPS only,
//!     no credentials in the URL, every resolved address checked, the validated address PINNED on
//!     the client, redirects off.
//!   * [`check_internal_url`] / [`internal_client`] — OUR OWN sibling apps. Those live on the fleet
//!     network and are dialled over plain http on loopback today (20 `app_connections` rows), so a
//!     tenant rule cannot apply to them. The internal door is narrower instead: the host must be a
//!     loopback/private address, a docker-network name, or one of OUR domains — never an arbitrary
//!     tenant host.
//!
//! WHY PIN. Resolving the name ourselves and handing reqwest the *name* re-opens the TOCTOU hole
//! this module exists to close (rebinding). Pinning the validated `SocketAddr` with
//! `ClientBuilder::resolve` means the socket is opened to the address that was checked. That is
//! also why the check runs at send time: a URL written today may resolve differently tomorrow.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use serde_json::Value;
use sha2::Digest as _;

use crate::errors::AppError;

/// A stored URL longer than this is not a webhook, it is a payload.
const MAX_URL_CHARS: usize = 2048;
/// The whole exchange must fail fast: a caller waiting on an integration must never wait on it.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Bodies are read to be validated/relayed, never archived; cap what we are willing to hold.
const MAX_BODY_BYTES: usize = 512 * 1024;

/// The fleet's own domains. A base_url pointing at one of these is our sibling app, not a tenant.
/// Deliberately a suffix match on the registrable domain: `app.funnelswift.net` and
/// `funnelswift.net` are both ours.
pub const SIBLING_DOMAINS: &[&str] = &[
    "funnelswift.net",
    "incentiveswift.com",
    "workflowswift.com",
    "adaswift.com",
    "coreswiftcrm.com",
    "missedcallrespondr.com",
    "multi-directory.com",
    "swiftsoftware.dev",
    "swiftsoftware.com",
];

/// What an outbound call returns: the status, the parsed JSON body when the peer sent JSON, and the
/// SHA-256 of the raw body. The hash is what an audit row stores — never the body itself.
#[derive(Debug)]
pub struct OutboundResponse {
    pub status: u16,
    pub body: Option<Value>,
    pub body_sha256: String,
}

/// Refuse a URL that is not a plain, absolute HTTPS webhook address.
///
/// This is the part that needs no network: cheap enough to run on every write (so a bad URL is
/// refused at the console with a 400 instead of being stored and failing later) and run again
/// inside [`pinned_client`] because a row can predate this check.
pub fn check_url(raw: &str) -> Result<url::Url, AppError> {
    if raw.trim().is_empty() {
        return Err(AppError::BadRequest(
            "webhook_url is required and must be an absolute https URL".into(),
        ));
    }
    if raw.chars().count() > MAX_URL_CHARS {
        return Err(AppError::BadRequest(format!(
            "webhook_url is too long: the maximum is {MAX_URL_CHARS} characters"
        )));
    }
    let parsed = url::Url::parse(raw.trim())
        .map_err(|_| AppError::BadRequest("webhook_url is not a valid absolute URL".into()))?;
    if parsed.scheme() != "https" {
        return Err(AppError::BadRequest(
            "webhook_url must use https (http and other schemes are refused)".into(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::BadRequest(
            "webhook_url must not carry credentials in the URL; use the signing secret field"
                .into(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::BadRequest("webhook_url has no host".into()))?;
    if host.len() > 253 {
        return Err(AppError::BadRequest("webhook_url host is too long".into()));
    }

    let name = host.trim_end_matches('.').to_ascii_lowercase();
    // Names that resolve inside the deployment itself. Refusing them by name costs nothing and
    // keeps the clear error in front of an operator who typed `localhost`.
    if name == "localhost"
        || name.ends_with(".localhost")
        || name.ends_with(".local")
        || name.ends_with(".internal")
        || name.ends_with(".home.arpa")
        || name == "metadata.google.internal"
        || name == "host.docker.internal"
    {
        return Err(AppError::BadRequest(format!(
            "webhook_url host '{host}' is internal and cannot be called"
        )));
    }

    // Literal addresses are checkable without DNS, and this is the case an attacker reaches for
    // first because it needs no rebinding at all.
    let literal = name.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = literal.parse::<IpAddr>() {
        if is_blocked(ip) {
            return Err(AppError::BadRequest(format!(
                "webhook_url host '{host}' is a private, loopback or link-local address and cannot be called"
            )));
        }
    }
    Ok(parsed)
}

/// Refuse a sibling-app base URL that is not ours.
///
/// The internal door exists because our own apps answer on loopback over plain http. It is NOT a
/// general "allow private addresses" door: an arbitrary tenant host is refused, so a tenant cannot
/// turn a connector into a probe of the fleet network or a plain-http egress.
pub fn check_internal_url(raw: &str) -> Result<url::Url, AppError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(AppError::BadRequest(
            "base_url is required and must be an absolute URL".into(),
        ));
    }
    if raw.chars().count() > MAX_URL_CHARS {
        return Err(AppError::BadRequest("base_url is too long".into()));
    }
    let parsed = url::Url::parse(raw)
        .map_err(|_| AppError::BadRequest("base_url is not a valid absolute URL".into()))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(AppError::BadRequest(
            "base_url must be an http or https URL".into(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::BadRequest("base_url has no host".into()))?;
    let name = host.trim_end_matches('.').to_ascii_lowercase();

    let literal = name.trim_start_matches('[').trim_end_matches(']');
    let literal_ip = literal.parse::<IpAddr>().ok();
    let is_ours = if let Some(ip) = literal_ip {
        // Loopback / private / docker-network literal: the fleet's own network only.
        match ip {
            IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || is_docker_bridge(ip),
            IpAddr::V6(v6) => v6.is_loopback(),
        }
    } else {
        name == "localhost"
            || name == "host.docker.internal"
            || SIBLING_DOMAINS
                .iter()
                .any(|d| name == *d || name.ends_with(&format!(".{d}")))
    };

    if !is_ours {
        return Err(AppError::BadRequest(format!(
            "base_url host '{host}' is not a SwiftSoftware app address; a connector may only call the fleet"
        )));
    }
    // Plain http is only acceptable on the fleet's own network. Over the public internet the
    // transport would be readable and forgeable, so our own public domains must use https too.
    if scheme == "http"
        && !(literal_ip
            .map(|ip| match ip {
                IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
                IpAddr::V6(v6) => v6.is_loopback(),
            })
            .unwrap_or(false)
            || name == "localhost"
            || name == "host.docker.internal")
    {
        return Err(AppError::BadRequest(
            "base_url must use https unless it points at the fleet network".into(),
        ));
    }
    Ok(parsed)
}

fn is_docker_bridge(ip: IpAddr) -> bool {
    // 172.16/12 covers the docker bridge (172.17.0.1) and any user-defined network.
    matches!(ip, IpAddr::V4(v4) if v4.octets()[0] == 172 && (16..=31).contains(&v4.octets()[1]))
}

/// True when an address is outside the public internet (or is metadata-adjacent).
///
/// Deliberately over-blocking rather than under-blocking: a tenant webhook to a documentation
/// address is useless anyway, and a miss here is an SSRF.
pub fn is_blocked(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_blocked(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ipv4_blocked(v4);
            }
            let seg = v6.segments();
            v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                // unique-local fc00::/7, link-local fe80::/10
                || (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
                // documentation 2001:db8::/32
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)
                // 6to4 and Teredo can embed an arbitrary (private) IPv4
                || (seg[0] == 0x2002)
                || (seg[0] == 0x2001 && seg[1] == 0x0000)
                // IPv4-compatible ::a.b.c.d (deprecated, still resolvable)
                || (seg[0] == 0
                    && seg[1] == 0
                    && seg[2] == 0
                    && seg[3] == 0
                    && seg[4] == 0
                    && seg[5] == 0)
        }
    }
}

fn ipv4_blocked(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_private()
        || o[0] == 0
        || (o[0] == 100 && (64..=127).contains(&o[1]))
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || o[0] >= 240
        || (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113)
}

/// Resolve `url`'s host, refuse if ANY answer is non-public, and return the addresses in order.
pub async fn resolve_checked(parsed: &url::Url) -> Result<Vec<SocketAddr>, AppError> {
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::BadRequest("webhook_url has no host".into()))?;
    let port = parsed.port_or_known_default().unwrap_or(443);
    let target = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((target.as_str(), port))
        .await
        .map_err(|e| {
            AppError::ServiceUnavailable(format!("webhook_url host could not be resolved: {e}"))
        })?
        .collect();
    if addrs.is_empty() {
        return Err(AppError::ServiceUnavailable(
            "webhook_url host resolved to no addresses".into(),
        ));
    }
    for addr in &addrs {
        if is_blocked(addr.ip()) {
            return Err(AppError::BadRequest(format!(
                "webhook_url host '{host}' resolves to a private or link-local address ({}); refusing to connect",
                addr.ip()
            )));
        }
    }
    Ok(addrs)
}

/// Validate a tenant URL and return a client PINNED to the validated address.
///
/// Redirects are off and the name is not resolved again at connect time, so the socket this client
/// opens is the one that was inspected. `timeout` bounds the whole exchange.
pub async fn pinned_client(
    raw_url: &str,
    timeout: Duration,
) -> Result<(url::Url, reqwest::Client), AppError> {
    let parsed = check_url(raw_url)?;
    let addrs = resolve_checked(&parsed).await?;
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::BadRequest("webhook_url has no host".into()))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .connect_timeout(CONNECT_TIMEOUT)
        .resolve(&host, addrs[0])
        .build()
        .map_err(|e| {
            AppError::ServiceUnavailable(format!("outbound client could not be built: {e}"))
        })?;
    Ok((parsed, client))
}

/// The INTERNAL client for our own sibling apps: no redirects, bounded timeouts.
///
/// It performs no address pinning because these calls go to our own loopback/private endpoints —
/// the URL itself was checked by [`check_internal_url`] at the connector boundary.
pub fn internal_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// POST `payload` as JSON to a tenant-supplied webhook, under every S7 rule.
pub async fn post_json(raw_url: &str, payload: &Value) -> Result<OutboundResponse, AppError> {
    let (parsed, client) = pinned_client(raw_url, REQUEST_TIMEOUT).await?;
    let resp = client
        .post(parsed)
        .header("content-type", "application/json")
        .json(payload)
        .send()
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("outbound request failed: {e}")))?;

    let status = resp.status().as_u16();
    if let Some(len) = resp.content_length() {
        if len as usize > MAX_BODY_BYTES {
            return Err(AppError::BadRequest(format!(
                "outbound response body is larger than {MAX_BODY_BYTES} bytes; refusing to read it"
            )));
        }
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("outbound response unreadable: {e}")))?;
    if bytes.len() > MAX_BODY_BYTES {
        return Err(AppError::BadRequest(format!(
            "outbound response body is larger than {MAX_BODY_BYTES} bytes; refusing to read it"
        )));
    }
    let body_sha256 = sha2::Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(OutboundResponse {
        status,
        body: serde_json::from_slice(&bytes).ok(),
        body_sha256,
    })
}

/// Refuse a tenant rule whose `Webhook` action points somewhere the outbound guard would refuse.
///
/// Automation rules are built in the console, so the same rule the console shows must answer a
/// plain-English 400 here — otherwise the URL is stored, every firing is refused at send time, and
/// the owner believes their automation is wired (`src/automation/actions.rs` logs the refusal, but
/// the console is where it can actually be acted on).
pub fn check_action_config_url(action_type: &str, config: &Value) -> Result<(), AppError> {
    let is_webhook = action_type.eq_ignore_ascii_case("webhook");
    if !is_webhook {
        return Ok(());
    }
    let raw = config
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        return Err(AppError::Validation(
            "A webhook action needs a webhook URL — that is where the event is sent.".into(),
        ));
    }
    check_url(raw).map_err(|e| match e {
        AppError::BadRequest(m) => AppError::Validation(m),
        other => other,
    })?;
    Ok(())
}

/// Check every base URL a connector credential carries, before any connector dials it.
///
/// The five native connectors read `base_url` (or the legacy `api_url`) out of the credential
/// blob; validating HERE — the one dispatcher both test and push/pull go through — means a new
/// connector cannot forget the check.
pub fn check_internal_credentials(credentials: &Value) -> Result<(), String> {
    for key in ["base_url", "api_url", "instance_url"] {
        if let Some(raw) = credentials.get(key).and_then(|v| v.as_str()) {
            if raw.trim().is_empty() {
                continue;
            }
            check_internal_url(raw).map_err(|e| match e {
                AppError::BadRequest(m) => m,
                other => other.to_string(),
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_every_internal_literal() {
        for bad in [
            "https://127.0.0.1/hook",
            "https://127.0.0.2:8443/hook",
            "https://169.254.169.254/latest/meta-data/",
            "https://10.0.0.5/hook",
            "https://172.16.4.4/hook",
            "https://192.168.1.1/hook",
            "https://100.64.0.1/hook",
            "https://0.0.0.0/hook",
            "https://[::1]/hook",
            "https://[fd00::1]/hook",
            "https://[fe80::1]/hook",
            "https://[::ffff:127.0.0.1]/hook",
        ] {
            assert!(check_url(bad).is_err(), "should refuse {bad}");
        }
    }

    #[test]
    fn refuses_scheme_userinfo_and_internal_names() {
        for bad in [
            "http://example.com/hook",
            "ftp://example.com/hook",
            "https://user:pass@example.com/hook",
            "https://localhost/hook",
            "https://box.local/hook",
            "https://metadata.google.internal/computeMetadata/v1/",
            "not a url",
            "",
        ] {
            assert!(check_url(bad).is_err(), "should refuse {bad}");
        }
    }

    #[test]
    fn accepts_a_plain_public_https_url() {
        let u = check_url("https://hooks.zapier.com/hooks/catch/1/abc").expect("public url");
        assert_eq!(u.scheme(), "https");
    }

    #[test]
    fn ipv4_predicate_matches_the_spec() {
        for bad in [
            "127.0.0.1",
            "10.1.2.3",
            "169.254.169.254",
            "192.168.0.1",
            "100.100.100.200",
            "240.0.0.1",
        ] {
            assert!(is_blocked(bad.parse().unwrap()), "{bad} must be blocked");
        }
        for good in ["8.8.8.8", "1.1.1.1", "203.0.114.10"] {
            assert!(!is_blocked(good.parse().unwrap()), "{good} must be allowed");
        }
    }

    #[test]
    fn webhook_action_config_is_refused_at_the_console() {
        // A stored Webhook rule is a tenant-supplied destination, so the console door must refuse
        // the same shapes the sender does — with a validation error a form can show.
        for bad in [
            "https://127.0.0.1/hook",
            "https://169.254.169.254/latest/meta-data/",
            "http://example.com/hook",
            "https://localhost/hook",
        ] {
            let cfg = serde_json::json!({ "url": bad });
            let err = check_action_config_url("Webhook", &cfg).expect_err("should refuse");
            assert!(matches!(err, AppError::Validation(_)), "{bad}: {err:?}");
        }
        let ok = serde_json::json!({ "url": "https://hooks.zapier.com/hooks/catch/1/abc" });
        assert!(check_action_config_url("Webhook", &ok).is_ok());
        // Non-webhook actions carry no URL and must not be blocked by this check.
        let email = serde_json::json!({ "to": "a@example.com", "subject": "s", "body": "b" });
        assert!(check_action_config_url("send_email", &email).is_ok());
        // A webhook action with no URL is refused with its own sentence, not a silent no-op.
        assert!(check_action_config_url("Webhook", &serde_json::json!({})).is_err());
    }

    #[test]
    fn internal_door_accepts_the_fleet_and_nothing_else() {
        for good in [
            "http://127.0.0.1:8080",
            "http://172.17.0.1:9000",
            "http://host.docker.internal:3000",
            "https://app.funnelswift.net",
            "https://funnelswift.net/api",
            "https://app.incentiveswift.com",
        ] {
            assert!(check_internal_url(good).is_ok(), "should accept {good}");
        }
        for bad in [
            "https://evil.example.com",
            "http://evil.example.com",
            "http://app.funnelswift.net",
            "ftp://127.0.0.1",
            "https://funnelswift.net.evil.example",
            "",
        ] {
            assert!(check_internal_url(bad).is_err(), "should refuse {bad}");
        }
    }

    /// The send path refuses BEFORE a socket exists: a loopback listener must see zero connections.
    #[tokio::test]
    async fn post_json_never_connects_to_loopback_or_metadata() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let err = post_json(
            &format!("https://{addr}/hook"),
            &serde_json::json!({"a": 1}),
        )
        .await
        .expect_err("loopback must be refused");
        assert!(matches!(err, AppError::BadRequest(_)), "got {err:?}");
        assert!(
            tokio::time::timeout(Duration::from_millis(250), listener.accept())
                .await
                .is_err(),
            "a connection was attempted against loopback"
        );

        let err = post_json(
            "https://169.254.169.254/latest/meta-data/",
            &serde_json::json!({"a": 1}),
        )
        .await
        .expect_err("metadata address must be refused");
        assert!(matches!(err, AppError::BadRequest(_)), "got {err:?}");
    }
}
