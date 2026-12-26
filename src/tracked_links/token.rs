//! Signed per-recipient link tokens (kanban t_8c8bdba2).
//!
//! A tracked redirect is `/t/<token>`. The token is an HMAC-SHA256-signed, base64url payload that
//! carries WHO was mailed (tenant + contact), WHICH message it went in, WHERE it goes, and WHICH tag(s)
//! a click must apply. It is signed with the app's own secret under a distinct domain prefix, so a
//! link token can never be presented as a session JWT and vice versa.
//!
//! WHY A SIGNED PAYLOAD AND NOT A ROW: the recipient must not be identified by a raw uuid in a URL
//! (David, 2026-12-08: "no PII in the URL"), and a per-recipient row for every link in every message
//! would turn a newsletter into thousands of rows. A signed payload is opaque, cannot be forged or
//! edited into another contact's redirect, and needs no table.
//!
//! The destination and tag ids are SNAPSHOTTED at send time. Editing a link afterwards changes future
//! mail, never a message already delivered — the person who clicked gets what the message promised.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

/// Four hundred days: long enough that an old newsletter still works, short enough that a leaked
/// token is not a permanent key to a contact's behaviour record.
const TTL_SECONDS: i64 = 400 * 24 * 60 * 60;

/// The signed payload. Short field names keep the URL inside every mail client's line limits.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkPayload {
    /// Tenant (workspace) the link belongs to.
    pub t: Uuid,
    /// Contact the message was addressed to.
    pub c: Uuid,
    /// `outbound_messages.id` the link was rendered into.
    pub m: Uuid,
    /// `tracked_links.id`.
    pub l: Uuid,
    /// Destination, snapshotted at send time.
    pub d: String,
    /// Tags to apply on click (may be empty: the click is still counted).
    #[serde(default)]
    pub g: Vec<Uuid>,
    /// Human label, for the click log.
    #[serde(default)]
    pub b: String,
    /// `link_tokens.id` ledger row minted with this token (kanban t_30de16b1).
    #[serde(default)]
    pub k: Option<Uuid>,
    /// Completion tag id — applied only on a completion signal (or after `q` clicks).
    #[serde(default)]
    pub z: Option<Uuid>,
    /// How many real clicks on this link complete it (0 = completion signal only).
    #[serde(default)]
    pub q: i32,
    /// Automation rule this link starts when clicked (optional).
    #[serde(default)]
    pub a: Option<Uuid>,
    /// Link category slug (from link_categories), for the LinkClicked trigger's filter.
    #[serde(default)]
    pub cat: String,
    /// Bot/scanner filtering on? (defaults on for tokens minted before this field existed).
    #[serde(default = "default_true")]
    pub f: bool,
    /// Expiry, unix seconds.
    pub x: i64,
}

fn default_true() -> bool {
    true
}

fn key(secret: &str) -> String {
    format!("coreswift-tracked-link-v1:{secret}")
}

fn mac_of(secret: &str, body: &str) -> Option<Vec<u8>> {
    let mut mac = HmacSha256::new_from_slice(key(secret).as_bytes()).ok()?;
    mac.update(body.as_bytes());
    Some(mac.finalize().into_bytes().to_vec())
}

/// Mint a token for one recipient. `now` is passed in so the caller can reuse a clock read.
pub fn sign(secret: &str, mut p: LinkPayload, now: i64) -> String {
    p.x = now + TTL_SECONDS;
    let json = serde_json::to_vec(&p).unwrap_or_default();
    let body = URL_SAFE_NO_PAD.encode(&json);
    match mac_of(secret, &body) {
        Some(sig) => format!("{body}.{}", URL_SAFE_NO_PAD.encode(sig)),
        // An HMAC failure means the key itself is unusable; return the body without a signature so
        // `verify` refuses it rather than silently minting an unsigned link.
        None => body,
    }
}

/// Recover a payload, or `None` for a forged, truncated or expired token. The MAC is verified in
/// constant time and over the exact encoded body, so no field can be edited.
pub fn verify(secret: &str, token: &str, now: i64) -> Option<LinkPayload> {
    let (body, sig_b64) = token.split_once('.')?;
    let sig = URL_SAFE_NO_PAD.decode(sig_b64).ok()?;
    let expected = mac_of(secret, body)?;
    if sig.len() != expected.len() {
        return None;
    }
    // Constant-time compare without pulling in a new dependency.
    let mut diff = 0u8;
    for (a, b) in sig.iter().zip(expected.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return None;
    }
    let json = URL_SAFE_NO_PAD.decode(body).ok()?;
    let p: LinkPayload = serde_json::from_slice(&json).ok()?;
    if p.x < now {
        return None;
    }
    if p.d.trim().is_empty() || !(p.d.starts_with("http://") || p.d.starts_with("https://")) {
        return None;
    }
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> LinkPayload {
        LinkPayload {
            t: Uuid::new_v4(),
            c: Uuid::new_v4(),
            m: Uuid::new_v4(),
            l: Uuid::new_v4(),
            d: "https://example.com/offer".into(),
            g: vec![Uuid::new_v4()],
            b: "Interest: Demo".into(),
            k: None,
            z: None,
            q: 0,
            a: None,
            cat: "offer".into(),
            f: true,
            x: 0,
        }
    }

    #[test]
    fn a_token_round_trips() {
        let p = payload();
        let tok = sign("secret", p.clone(), 1_000);
        let got = verify("secret", &tok, 1_001).expect("valid");
        assert_eq!(got.t, p.t);
        assert_eq!(got.c, p.c);
        assert_eq!(got.d, p.d);
        assert_eq!(got.g, p.g);
    }

    #[test]
    fn an_edited_payload_is_refused() {
        let tok = sign("secret", payload(), 1_000);
        let (body, sig) = tok.split_once('.').unwrap();
        let json = URL_SAFE_NO_PAD.decode(body).unwrap();
        let mut v: serde_json::Value = serde_json::from_slice(&json).unwrap();
        v["d"] = serde_json::json!("https://evil.example");
        let forged = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&v).unwrap()),
            sig
        );
        assert!(verify("secret", &forged, 1_001).is_none());
    }

    #[test]
    fn another_secret_is_refused() {
        let tok = sign("secret", payload(), 1_000);
        assert!(verify("other", &tok, 1_001).is_none());
    }

    #[test]
    fn an_expired_token_is_refused() {
        let tok = sign("secret", payload(), 1_000);
        assert!(verify("secret", &tok, 1_000 + TTL_SECONDS + 1).is_none());
    }
}
