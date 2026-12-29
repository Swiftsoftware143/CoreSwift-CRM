//! Outgoing webhooks to URLs an account owner added themselves.
//!
//! Signing: header `CoreSwift-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256(secret, "<t>.<body>")>`.
//! Retries: 1 min, 5 min, 30 min, 2 h, 6 h, 12 h, 24 h, then the delivery is marked dead.
//! Safety: https only, no private or internal addresses (checked again at send time, with the
//! checked address pinned so DNS can't be switched), no redirects, 10 second timeout.

use std::net::IpAddr;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::error::{CalError, Result};

type HmacSha256 = Hmac<Sha256>;

pub const BACKOFF_SECONDS: [i64; 7] = [60, 300, 1800, 7200, 21600, 43200, 86400];
/// First try plus seven retries.
pub const MAX_ATTEMPTS: u32 = 8;

pub fn sign(secret: &str, timestamp: i64, body: &[u8]) -> String {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(secret.as_bytes())
        .expect("HMAC takes any key length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

pub fn signature_header(secret: &str, timestamp: i64, body: &[u8]) -> String {
    format!("t={timestamp},v1={}", sign(secret, timestamp, body))
}

/// What the receiving app runs to check a delivery is really from CoreSwift. Rejects anything
/// older than `tolerance_secs`.
pub fn verify(
    secret: &str,
    header: &str,
    body: &[u8],
    now: DateTime<Utc>,
    tolerance_secs: i64,
) -> bool {
    let mut t: Option<i64> = None;
    let mut sigs = Vec::new();
    for part in header.split(',') {
        if let Some(v) = part.trim().strip_prefix("t=") {
            t = v.parse().ok();
        } else if let Some(v) = part.trim().strip_prefix("v1=") {
            sigs.push(v.to_string());
        }
    }
    let Some(t) = t else { return false };
    if (now.timestamp() - t).abs() > tolerance_secs {
        return false;
    }
    let Ok(mut mac) = <HmacSha256 as KeyInit>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(t.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    sigs.iter().any(|s| {
        hex::decode(s)
            .map(|raw| mac.clone().verify_slice(&raw).is_ok())
            .unwrap_or(false)
    })
}

/// When to try again after `attempts` tries have failed, or None to give up.
pub fn next_attempt(attempts: u32, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    if attempts >= MAX_ATTEMPTS {
        return None;
    }
    let i = (attempts.saturating_sub(1) as usize).min(BACKOFF_SECONDS.len() - 1);
    Some(now + Duration::seconds(BACKOFF_SECONDS[i]))
}

pub fn ip_is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..=127).contains(&o[1])) // carrier-grade NAT
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (18..=19).contains(&o[1]))
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_public(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // unique local
                || (seg[0] & 0xffc0) == 0xfe80 // link local
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)) // documentation
        }
    }
}

/// Checks done when an owner adds a URL.
pub fn validate_url(raw: &str) -> Result<url::Url> {
    let u = url::Url::parse(raw.trim()).map_err(|_| CalError::bad("that isn't a valid URL"))?;
    if u.scheme() != "https" {
        return Err(CalError::bad("webhook URLs must start with https://"));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(CalError::bad(
            "put no user name or password in the webhook URL; use the signing secret",
        ));
    }
    let host = u
        .host_str()
        .ok_or_else(|| CalError::bad("the webhook URL needs a host name"))?
        .to_ascii_lowercase();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return Err(CalError::bad("webhook URLs must be public addresses"));
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>()
        && !ip_is_public(ip)
    {
        return Err(CalError::bad("webhook URLs must be public addresses"));
    }
    if raw.len() > 2000 {
        return Err(CalError::bad("that URL is too long"));
    }
    Ok(u)
}

/// How a delivery leaves the server. Tests use a fake one.
#[async_trait]
pub trait WebhookTransport: Send + Sync + 'static {
    /// POST `body` with `headers`. Ok(status code) when the server answered at all.
    async fn post(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> std::result::Result<u16, String>;
}

/// Refuses every send. Used when the "http" feature is off.
pub struct NoTransport;

#[async_trait]
impl WebhookTransport for NoTransport {
    async fn post(
        &self,
        _url: &str,
        _h: &[(String, String)],
        _b: Vec<u8>,
    ) -> std::result::Result<u16, String> {
        Err("webhook sending isn't built into this server".into())
    }
}

#[cfg(feature = "http")]
pub struct HttpsTransport;

#[cfg(feature = "http")]
#[async_trait]
impl WebhookTransport for HttpsTransport {
    async fn post(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> std::result::Result<u16, String> {
        let u = validate_url(url).map_err(|e| e.to_string())?;
        let host = u.host_str().ok_or("no host")?.to_string();
        let port = u.port_or_known_default().unwrap_or(443);
        let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|e| format!("could not look up {host}: {e}"))?
            .collect();
        if addrs.is_empty() || addrs.iter().any(|a| !ip_is_public(a.ip())) {
            return Err(format!("{host} points to a private or internal address"));
        }
        let client = reqwest::Client::builder()
            .resolve(&host, addrs[0])
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .user_agent("CoreSwift-Webhooks/1.0")
            .build()
            .map_err(|e| e.to_string())?;
        let mut req = client.post(u.as_str()).body(body);
        for (k, v) in headers {
            req = req.header(k, v);
        }
        let resp = req.send().await.map_err(|e| format!("send failed: {e}"))?;
        Ok(resp.status().as_u16())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_verify_and_expire() {
        let now = Utc::now();
        let body = br#"{"type":"booking.created"}"#;
        let h = signature_header("whsec_test", now.timestamp(), body);
        assert!(verify("whsec_test", &h, body, now, 300));
        assert!(!verify("whsec_other", &h, body, now, 300));
        assert!(!verify("whsec_test", &h, b"tampered", now, 300));
        assert!(!verify(
            "whsec_test",
            &h,
            body,
            now + Duration::seconds(301),
            300
        ));
    }

    #[test]
    fn backoff_then_give_up() {
        let now = Utc::now();
        assert_eq!(next_attempt(1, now), Some(now + Duration::seconds(60)));
        assert_eq!(next_attempt(2, now), Some(now + Duration::seconds(300)));
        assert_eq!(next_attempt(7, now), Some(now + Duration::seconds(86400)));
        assert_eq!(next_attempt(8, now), None);
    }

    #[test]
    fn url_rules() {
        assert!(validate_url("https://hooks.example.com/coreswift").is_ok());
        assert!(validate_url("http://hooks.example.com/x").is_err());
        assert!(validate_url("https://localhost/x").is_err());
        assert!(validate_url("https://10.0.0.5/x").is_err());
        assert!(validate_url("https://169.254.169.254/latest").is_err());
        assert!(validate_url("https://[::1]/x").is_err());
        assert!(validate_url("https://user:pw@hooks.example.com/x").is_err());
        assert!(ip_is_public("8.8.8.8".parse().unwrap()));
        assert!(!ip_is_public("100.64.0.1".parse().unwrap()));
        assert!(!ip_is_public("::ffff:127.0.0.1".parse().unwrap()));
    }
}
