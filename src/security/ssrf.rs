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

/// Refuse a response body the moment it grows past `cap`, instead of buffering it and checking after.
///
/// A tenant supplies the destination (`webhook_endpoints.url`, a custom AI `base_url`), so the
/// response is attacker-controlled. `resp.bytes()` reads the WHOLE body first: measured live on
/// 2026-12-10, a 32 MB chunked stream (no Content-Length) was fully buffered twice — once on the
/// success path (+52 MB resident to end in "unreadable JSON") and once on the error path (+70 MB to
/// print 240 characters). A Content-Length is a hint, not a bound; only the read loop is.
pub async fn read_body_capped(
    mut resp: reqwest::Response,
    cap: usize,
) -> Result<Vec<u8>, AppError> {
    if let Some(len) = resp.content_length() {
        if len as usize > cap {
            return Err(body_too_large(cap));
        }
    }
    let mut buf: Vec<u8> = Vec::with_capacity(cap.min(64 * 1024));
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("outbound response unreadable: {e}")))?
    {
        if buf.len() + chunk.len() > cap {
            return Err(body_too_large(cap));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn body_too_large(cap: usize) -> AppError {
    AppError::BadRequest(format!(
        "outbound response body is larger than {cap} bytes; refusing to read it"
    ))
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
    let bytes = read_body_capped(resp, MAX_BODY_BYTES).await?;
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

    /// A local server answering with HTTP chunked, paced so a reader that runs past the cap is
    /// measurable at the *server* (payload bytes successfully written), not just in the client.
    fn spawn_streaming_server(
        total: usize,
        chunk: usize,
        delay_ms: u64,
    ) -> (
        std::net::SocketAddr,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("addr");
        let written = Arc::new(AtomicUsize::new(0));
        let w = written.clone();
        let task = tokio::spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut buf = [0u8; 2048];
            let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
            tokio::io::AsyncWriteExt::write_all(
                &mut sock,
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .await
            .expect("head");
            let payload = vec![b'x'; chunk];
            let mut frame = format!("{chunk:x}\r\n").into_bytes();
            frame.extend_from_slice(&payload);
            frame.extend_from_slice(b"\r\n");
            let mut sent = 0usize;
            while sent < total {
                if tokio::io::AsyncWriteExt::write_all(&mut sock, &frame)
                    .await
                    .is_err()
                {
                    break;
                }
                sent += chunk;
                w.store(sent, Ordering::SeqCst);
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
            }
            if sent >= total {
                let _ = tokio::io::AsyncWriteExt::write_all(&mut sock, b"0\r\n\r\n").await;
            }
            w.store(sent, Ordering::SeqCst);
        });
        (addr, written, task)
    }

    /// THE regression: a body with NO Content-Length must be refused WHILE it is being read. Before
    /// this helper, `resp.bytes()` read every byte first (measured live: 32 MB buffered to end in
    /// "unreadable JSON"), so the server would have delivered all 8 MB here.
    #[tokio::test]
    async fn read_body_capped_stops_reading_at_the_cap() {
        use std::sync::atomic::Ordering;
        let (addr, written, server) = spawn_streaming_server(8 * 1024 * 1024, 4096, 2);
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/hook"))
            .send()
            .await
            .expect("send");
        let started = std::time::Instant::now();
        let err = read_body_capped(resp, 64 * 1024)
            .await
            .expect_err("an endless body must be refused");
        let elapsed = started.elapsed();
        assert!(matches!(err, AppError::BadRequest(_)), "got {err:?}");
        assert!(
            elapsed < Duration::from_secs(2),
            "refusal must not wait for the whole body: {elapsed:?}"
        );
        // Give the server a beat to observe the close, then judge what it was allowed to send.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let got = written.load(Ordering::SeqCst);
        assert!(
            got >= 64 * 1024,
            "the server should have delivered at least the cap before the refusal, got {got}"
        );
        assert!(
            got < 2 * 1024 * 1024,
            "the reader kept draining past the cap: the server wrote {got} of 8 MB"
        );
        server.abort();
    }

    /// The cap is inclusive: a body of exactly the cap is legitimate (a 512 KB webhook answer).
    #[tokio::test]
    async fn read_body_capped_accepts_a_body_exactly_at_the_cap() {
        let cap = 64 * 1024;
        let (addr, _written, server) = spawn_streaming_server(cap, 4096, 0);
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/hook"))
            .send()
            .await
            .expect("send");
        let bytes = read_body_capped(resp, cap).await.expect("exactly the cap");
        assert_eq!(bytes.len(), cap);
        server.abort();
    }

    /// A declared oversized length is refused before a single body byte is read.
    #[tokio::test]
    async fn read_body_capped_refuses_a_declared_oversize_without_reading() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut buf = [0u8; 2048];
            let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
            let _ = tokio::io::AsyncWriteExt::write_all(
                &mut sock,
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1048576\r\n\r\n",
            )
            .await;
            // No body: the client must have refused from the header alone.
            tokio::time::sleep(Duration::from_secs(2)).await;
        });
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/hook"))
            .send()
            .await
            .expect("send");
        let started = std::time::Instant::now();
        let err = read_body_capped(resp, 64 * 1024)
            .await
            .expect_err("declared oversize must be refused");
        assert!(matches!(err, AppError::BadRequest(_)), "got {err:?}");
        assert!(started.elapsed() < Duration::from_secs(1), "{err:?}");
        server.abort();
    }

    /// The control: an ordinary small JSON body is read whole and parses.
    #[tokio::test]
    async fn read_body_capped_reads_a_normal_body() {
        let body = br#"{"ok":true}"#;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut buf = [0u8; 2048];
            let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut buf).await;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            let _ = tokio::io::AsyncWriteExt::write_all(&mut sock, head.as_bytes()).await;
            let _ = tokio::io::AsyncWriteExt::write_all(&mut sock, body).await;
        });
        let resp = reqwest::Client::new()
            .get(format!("http://{addr}/hook"))
            .send()
            .await
            .expect("send");
        let bytes = read_body_capped(resp, MAX_BODY_BYTES)
            .await
            .expect("small body");
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(parsed["ok"], serde_json::json!(true));
        server.abort();
    }
}
