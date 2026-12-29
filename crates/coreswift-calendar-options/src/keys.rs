//! Account API keys and feed tokens: random generation, SHA-256 hashing, per-key rate limiting.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::{CalError, Result};

/// `prefix` followed by `bytes` random bytes in hex, from the operating system's generator.
pub fn random_token(prefix: &str, bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf)
        .map_err(|e| CalError::Store(format!("random generator failed: {e}")))?;
    Ok(format!("{prefix}{}", hex::encode(buf)))
}

pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub const API_KEY_PREFIX: &str = "cswk_";
pub const FEED_TOKEN_PREFIX: &str = "csfeed_";
pub const WEBHOOK_SECRET_PREFIX: &str = "whsec_";

/// Shown in lists so owners can tell keys apart: "cswk_3f9a1c".
pub fn display_prefix(key: &str) -> String {
    key.chars().take(API_KEY_PREFIX.len() + 6).collect()
}

/// Token bucket per API key. Defaults to 120 requests a minute with bursts up to 120.
pub struct RateLimiter {
    per_minute: f64,
    buckets: Mutex<HashMap<Uuid, (f64, Instant)>>,
}

impl RateLimiter {
    pub fn new(per_minute: u32) -> Self {
        RateLimiter {
            per_minute: per_minute.max(1) as f64,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    pub fn check(&self, key: Uuid) -> bool {
        let now = Instant::now();
        let mut g = self.buckets.lock().expect("rate limiter lock");
        let (tokens, last) = g.entry(key).or_insert((self.per_minute, now));
        let refill = now.duration_since(*last).as_secs_f64() * self.per_minute / 60.0;
        *tokens = (*tokens + refill).min(self.per_minute);
        *last = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        RateLimiter::new(120)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_and_hash_stably() {
        let a = random_token(API_KEY_PREFIX, 24).unwrap();
        let b = random_token(API_KEY_PREFIX, 24).unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with("cswk_") && a.len() == 5 + 48);
        assert_eq!(sha256_hex(&a), sha256_hex(&a));
        assert_eq!(display_prefix(&a).len(), 11);
    }

    #[test]
    fn rate_limiter_stops_bursts() {
        let r = RateLimiter::new(5);
        let k = Uuid::new_v4();
        assert!((0..5).all(|_| r.check(k)));
        assert!(!r.check(k));
        assert!(r.check(Uuid::new_v4()), "other keys have their own bucket");
    }
}
