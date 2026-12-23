//! Application configuration loaded from environment variables.
//!
//! All configuration is read from environment variables or a `.env` file.
//! Sensible defaults are provided for development.

use std::env;

/// Application configuration
#[derive(Clone, Debug)]
pub struct AppConfig {
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub redis_url: String,
    pub jwt_secret: String,
    pub jwt_access_expiry: i64,
    pub jwt_refresh_expiry: i64,
    pub auth_rate_limit_per_minute: u32,
    pub api_rate_limit_per_minute: u32,
    /// The general API limit's SECOND tier (kanban t_3130f105): the per-IP ceiling for requests that
    /// present a credential. A signed-in console session must not be throttled at the anonymous rate,
    /// so the console tier is the more generous of the two. `CONSOLE_RATE_LIMIT_PER_MINUTE`.
    pub console_rate_limit_per_minute: u32,
    pub score_cache_ttl: u64,
    pub list_cache_ttl: u64,
    pub session_cache_ttl: u64,
    pub db_min_connections: u32,
    pub db_max_connections: u32,
    pub internal_sync_key: String,
    /// The HMAC secret FunnelSwift signs `POST /api/internal/provision` with (kanban
    /// t_080ad5a1). Empty means "not configured": the receiver refuses every call with a 503
    /// rather than authenticate an empty signature.
    pub affiliate_hmac_secret: String,
    pub funnelswift_url: String,
    /// Telnyx's Ed25519 webhook public key (base64, 32 bytes) — the account key pair's public half
    /// from Telnyx Mission Control. `TELNYX_PUBLIC_KEY`. Both public Telnyx receivers verify every
    /// delivery against it and REFUSE when it is unset (kanban t_fd5000e1): an unverifiable delivery
    /// is never applied, so a deployment that has not set this key receives no inbound SMS or voice.
    pub telnyx_public_key: Option<String>,
    /// Telnyx's API host. Overridable so an acceptance run can point the transport at a local
    /// Telnyx-shaped stub and prove the whole send -> receipt -> inbound loop without holding a
    /// credential (the same knob XrideDispatch carries, kanban t_edf692ca). `TELNYX_API_BASE`,
    /// default `https://api.telnyx.com`.
    pub telnyx_api_base: String,
    /// How far a Telnyx delivery's `telnyx-timestamp` may be from this server's clock, either way;
    /// inside it a captured delivery can still be replayed, so the replay guard only covers this
    /// window. `TELNYX_SIGNATURE_TOLERANCE_SECS`, clamped to `30..=86400`; Telnyx's own default is
    /// the 300-second `DEFAULT_SIGNATURE_TOLERANCE_SECS`.
    pub telnyx_signature_tolerance_secs: i64,
    /// How long a request BODY may take to arrive on the routes that read one, measured from the
    /// headers. A body that has not finished arriving within this many seconds is answered `408`
    /// and its task, connection and partially-read body buffer are released (kanban t_59745689);
    /// the handler's own work is not bounded by it. `BODY_READ_DEADLINE_SECS`.
    pub body_read_deadline_secs: u64,
    /// The apex every generated calendar address hangs off (`<subdomain>.<calendar_system_domain>`),
    /// kanban t_8457bfef. `CALENDAR_SYSTEM_DOMAIN`; defaults to the deployment's own apex, so an
    /// environment that does not set it is still correct.
    pub calendar_system_domain: String,
}

impl AppConfig {
    /// Load configuration from environment variables with sensible defaults.
    ///
    /// # Panics
    ///
    /// Panics if `DATABASE_URL` or `JWT_SECRET` are not set.
    pub fn from_env() -> Result<Self, anyhow::Error> {
        // Load .env file if it exists
        dotenvy::dotenv().ok();

        let host = env::var("APP_HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let port = env::var("APP_PORT")
            .unwrap_or_else(|_| "8080".to_string())
            .parse::<u16>()
            .map_err(|e| anyhow::anyhow!("Invalid APP_PORT: {}", e))?;

        let database_url = env::var("DATABASE_URL")
            .map_err(|_| anyhow::anyhow!("DATABASE_URL environment variable is required"))?;

        let redis_url =
            env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".to_string());

        let jwt_secret = env::var("JWT_SECRET")
            .map_err(|_| anyhow::anyhow!("JWT_SECRET environment variable is required"))?;

        #[allow(clippy::unwrap_used)]
        let jwt_access_expiry = env::var("JWT_ACCESS_TOKEN_EXPIRY")
            .unwrap_or_else(|_| "3600".to_string())
            .parse::<i64>()
            .map_err(|e| anyhow::anyhow!("Invalid JWT_ACCESS_TOKEN_EXPIRY: {}", e))?;

        #[allow(clippy::unwrap_used)]
        let jwt_refresh_expiry = env::var("JWT_REFRESH_TOKEN_EXPIRY")
            .unwrap_or_else(|_| "2592000".to_string())
            .parse::<i64>()
            .map_err(|e| anyhow::anyhow!("Invalid JWT_REFRESH_TOKEN_EXPIRY: {}", e))?;

        // 10, not 5 (kanban t_7be42aa6). The governor on this group is a VOLUME ceiling for
        // /register and /refresh — at 5/min it answered the SIXTH sign-in attempt with its generic
        // "Too many requests. Please slow down.", which hid the attempt limit entirely (the defect
        // this card closes). The binding constraint on sign-in is now the DB-backed attempt guard
        // (5 failures / 15 min per ACCOUNT and per IP), which is far stricter than 10/min: this
        // number only has to be high enough that the guard answers first.
        #[allow(clippy::unwrap_used)]
        let auth_rate_limit_per_minute = env::var("AUTH_RATE_LIMIT_PER_MINUTE")
            .unwrap_or_else(|_| "10".to_string())
            .parse::<u32>()
            .map_err(|e| anyhow::anyhow!("Invalid AUTH_RATE_LIMIT_PER_MINUTE: {}", e))?;

        #[allow(clippy::unwrap_used)]
        let api_rate_limit_per_minute = env::var("API_RATE_LIMIT_PER_MINUTE")
            .unwrap_or_else(|_| "120".to_string())
            .parse::<u32>()
            .map_err(|e| anyhow::anyhow!("Invalid API_RATE_LIMIT_PER_MINUTE: {}", e))?;

        #[allow(clippy::unwrap_used)]
        let console_rate_limit_per_minute = env::var("CONSOLE_RATE_LIMIT_PER_MINUTE")
            .unwrap_or_else(|_| "600".to_string())
            .parse::<u32>()
            .map_err(|e| anyhow::anyhow!("Invalid CONSOLE_RATE_LIMIT_PER_MINUTE: {}", e))?;

        #[allow(clippy::unwrap_used)]
        let score_cache_ttl = env::var("SCORE_CACHE_TTL")
            .unwrap_or_else(|_| "300".to_string())
            .parse::<u64>()
            .map_err(|e| anyhow::anyhow!("Invalid SCORE_CACHE_TTL: {}", e))?;

        #[allow(clippy::unwrap_used)]
        let list_cache_ttl = env::var("LIST_CACHE_TTL")
            .unwrap_or_else(|_| "120".to_string())
            .parse::<u64>()
            .map_err(|e| anyhow::anyhow!("Invalid LIST_CACHE_TTL: {}", e))?;

        #[allow(clippy::unwrap_used)]
        let session_cache_ttl = env::var("SESSION_CACHE_TTL")
            .unwrap_or_else(|_| "3600".to_string())
            .parse::<u64>()
            .map_err(|e| anyhow::anyhow!("Invalid SESSION_CACHE_TTL: {}", e))?;

        #[allow(clippy::unwrap_used)]
        let db_min_connections = env::var("DB_MIN_CONNECTIONS")
            .unwrap_or_else(|_| "5".to_string())
            .parse::<u32>()
            .map_err(|e| anyhow::anyhow!("Invalid DB_MIN_CONNECTIONS: {}", e))?;

        #[allow(clippy::unwrap_used)]
        let db_max_connections = env::var("DB_MAX_CONNECTIONS")
            .unwrap_or_else(|_| "20".to_string())
            .parse::<u32>()
            .map_err(|e| anyhow::anyhow!("Invalid DB_MAX_CONNECTIONS: {}", e))?;

        let internal_sync_key = env::var("INTERNAL_SYNC_KEY").unwrap_or_else(|_| "".to_string());

        // The affiliate provisioning receiver (kanban t_080ad5a1). Same fail-closed posture as
        // Telnyx below: unset is NOT a weaker mode, it makes the receiver refuse everything.
        let affiliate_hmac_secret = env::var("AFFILIATE_HMAC_SECRET")
            .ok()
            .map(|v| v.trim().to_string())
            .unwrap_or_default();

        let funnelswift_url =
            env::var("FUNNELSWIFT_URL").unwrap_or_else(|_| "http://localhost:8080".to_string());

        // Telnyx webhook signature verification (kanban t_fd5000e1). Unset or blank means "not
        // configured": the receivers refuse every delivery with a 503 and an ERROR log line rather
        // than accept one they cannot verify.
        let telnyx_public_key = env::var("TELNYX_PUBLIC_KEY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        // Where Telnyx's REST API lives. Unset or blank falls back to the real host, so a stray
        // `TELNYX_API_BASE=` line cannot break sending; a trailing slash is trimmed so URL joins
        // stay `${base}/v2/...`.
        let telnyx_api_base = env::var("TELNYX_API_BASE")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "https://api.telnyx.com".to_string());

        // Same posture as the body deadline below: a mistyped value falls back to the default and is
        // clamped, so it cannot become an outage. The floor is 30 s because a tighter window than
        // the sender's own clock skew would refuse genuine deliveries; the ceiling is 24 h because
        // beyond it the accepted-replay window is wider than a delivery's retry schedule.
        let telnyx_signature_tolerance_secs = env::var("TELNYX_SIGNATURE_TOLERANCE_SECS")
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(crate::telnyx::verify::DEFAULT_SIGNATURE_TOLERANCE_SECS)
            .clamp(30, 86_400);

        // Body-read deadline (kanban t_59745689). Same posture as the rest of this file's non-secret
        // knobs: unset or unparseable falls back to the default rather than refusing to boot, and the
        // value is clamped so a mistyped one cannot become an outage — 0 would answer 408 to every
        // request that carries a body, and a very large value would restore the unbounded hold this
        // closes.
        let body_read_deadline_secs = env::var("BODY_READ_DEADLINE_SECS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(crate::body_deadline::DEFAULT_BODY_READ_DEADLINE_SECS)
            .clamp(5, 300);

        Ok(AppConfig {
            host,
            port,
            database_url,
            redis_url,
            jwt_secret,
            jwt_access_expiry,
            jwt_refresh_expiry,
            auth_rate_limit_per_minute,
            api_rate_limit_per_minute,
            console_rate_limit_per_minute,
            score_cache_ttl,
            list_cache_ttl,
            session_cache_ttl,
            db_min_connections,
            db_max_connections,
            internal_sync_key,
            affiliate_hmac_secret,
            funnelswift_url,
            telnyx_public_key,
            telnyx_api_base,
            telnyx_signature_tolerance_secs,
            body_read_deadline_secs,
            calendar_system_domain: env::var("CALENDAR_SYSTEM_DOMAIN")
                .ok()
                .map(|v| {
                    v.trim()
                        .trim_start_matches('.')
                        .trim_end_matches('.')
                        .to_lowercase()
                })
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "coreswiftcrm.com".to_string()),
        })
    }
}
