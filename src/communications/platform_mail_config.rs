//! The PLATFORM mail transport: an admin-editable row first, the environment second.
//!
//! The platform transport is the sending identity every workspace WITHOUT its own credentials falls
//! back to (`resolve_email`). Until this module existed it read `EMAIL_API_URL` / `EMAIL_API_KEY` /
//! `EMAIL_FROM` and nothing else, so rotating that credential meant a shell edit of
//! `/etc/swift/env/coreswift.env` plus a container recreate — David could not manage it from the
//! admin panel, and nothing in the panel showed whether platform mail was configured at all
//! (kanban t_6a330ed2).
//!
//! ORDER — field by field, so a plain deploy can never regress today's working mail:
//!   1. the field in the `admin_settings` row keyed `email` (the fleet shape: provider / api_url /
//!      api_key / from_name / from_address);
//!   2. the `EMAIL_*` variable for THAT SAME field;
//!   3. nothing — which is logged and reported, never guessed.
//!
//! A half-filled row therefore still sends: a rotated key with no endpoint of its own rides on
//! `EMAIL_API_URL`. That is also why an EMPTY row is not "unconfigured" — it means "the server
//! environment carries this", which is exactly what `DELETE /api/admin/email-config` restores.
//!
//! The credential is SEALED at rest with the app's own `secret_box` envelope (`enc:v1:`), the same
//! one `provider_keys` uses. That envelope is tenant-scoped and this credential belongs to no
//! tenant, so it is sealed under a scope id of its own (`platform_scope`) — a platform ciphertext
//! copied into a tenant's row does not open, and a tenant's ciphertext copied here does not either.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use super::providers::{self, PlatformMail};

/// `admin_settings` key holding the platform transport.
pub const CONFIG_KEY: &str = "email";

/// Row description, so the row explains itself to whoever reads the table.
pub const DESCRIPTION: &str = "Platform mail transport (admin-editable): provider + credential";

/// The mask the GET serves and the panel echoes back untouched. A round-trip carrying this value
/// keeps the stored credential; only an explicitly emptied field clears it.
pub const MASK: &str = "••••••••";

/// The provider the platform transport uses when the row does not name one. `deliver_email` picks
/// its arm from the WORKSPACE's own `email_provider`, so the platform half this app can carry is
/// the Mailgun pair.
pub const DEFAULT_PROVIDER: &str = "mailgun";

/// The providers the PLATFORM transport can carry. A workspace's own SMTP/SendGrid choice is its
/// own credential (Integration Center / provider settings), not this one.
const PROVIDERS: [(&str, &str); 1] = [("mailgun", "Mailgun")];

/// The credential field of the config object. Sealed at rest, never served back.
const SECRET_FIELDS: [&str; 1] = ["api_key"];

/// The scope id a platform (not tenant-owned) credential is sealed under. A reserved constant, not
/// a tenant id: `secret_box` derives its key from `(CORESWIFT_SECRET, scope)`, so this value is
/// what keeps the platform credential's ciphertext unreadable from inside any tenant's envelope.
fn platform_scope() -> Uuid {
    Uuid::from_u128(0x0000_0000_0000_0000_0000_0000_c0de_0001)
}

/// A non-empty, trimmed string field of a config object.
pub fn field(cfg: &Value, key: &str) -> Option<String> {
    cfg.get(key)
        .and_then(|v| v.as_str())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Is this a destination the operator-alert path may mail? Deliberately looser than any mailer —
/// it refuses only what could never be an address, so a perfectly valid one is never rejected here.
pub fn plausible_address(addr: &str) -> bool {
    let a = addr.trim();
    !a.is_empty()
        && a.contains('@')
        && !a.starts_with('@')
        && !a.ends_with('@')
        && !a.chars().any(char::is_whitespace)
}

/// Is this a provider the platform transport can carry? (Never a silent fallback: the panel's
/// select is built from `providers_json`, and a value from anywhere else is refused by name.)
pub fn is_supported_provider(name: &str) -> bool {
    PROVIDERS.iter().any(|(value, _)| *value == name)
}

/// The provider list the GET serves and the panel renders.
pub fn providers_json() -> Value {
    Value::Array(
        PROVIDERS
            .iter()
            .map(|(value, label)| json!({ "value": value, "label": label }))
            .collect(),
    )
}

/// The allowed provider values, for an error message that names them.
pub fn provider_values() -> Vec<&'static str> {
    PROVIDERS.iter().map(|(value, _)| *value).collect()
}

/// Open the credential fields of a config object IN PLACE. A value without the envelope is a
/// legacy PLAINTEXT row and is passed through untouched (`secret_box::open` is the app-wide reader
/// and never fails).
fn open_secrets(cfg: &mut Value) {
    let Some(obj) = cfg.as_object_mut() else {
        return;
    };
    for name in SECRET_FIELDS {
        let stored = obj
            .get(name)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if stored.is_empty() || !crate::secret_box::is_sealed(&stored) {
            continue;
        }
        obj.insert(
            name.to_string(),
            Value::String(crate::secret_box::open(platform_scope(), &stored)),
        );
    }
}

/// Seal the credential fields of a config object IN PLACE, before it is stored.
///
/// FAILS CLOSED: with no master key (`CORESWIFT_SECRET`) configured, `secret_box::seal` errors and
/// the write is refused — a platform credential is never stored in the clear, and an empty field
/// stays empty rather than becoming a ciphertext of nothing.
pub fn seal_secrets(cfg: &mut Value) -> Result<(), crate::errors::AppError> {
    let Some(obj) = cfg.as_object_mut() else {
        return Ok(());
    };
    for name in SECRET_FIELDS {
        let current = obj
            .get(name)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if current.is_empty() || crate::secret_box::is_sealed(&current) {
            continue;
        }
        let sealed = crate::secret_box::seal(platform_scope(), &current)?;
        obj.insert(name.to_string(), Value::String(sealed));
    }
    Ok(())
}

/// Is the credential in a STORED (not opened) row already wearing the envelope? The panel reports
/// this, so "a key is saved" (the send path can use it) and "the key is encrypted at rest" cannot
/// silently disagree — they differ only between a write made outside this app's write path and the
/// next restart, whose `seal_legacy_config_secrets` converges the row.
pub fn stored_credential_sealed(row: &Value) -> bool {
    field(row, "api_key")
        .map(|key| crate::secret_box::is_sealed(&key))
        .unwrap_or(false)
}

/// Seal every credential still sitting in the clear in the `admin_settings.email` row.
///
/// `seal_secrets` covers this app's own write path, so a credential saved THROUGH the panel is
/// sealed before it is bound. This is the half that converges a row which arrived another way: a
/// database restored from a dump taken before the envelope existed, a manual SQL write, or a
/// rotation tool that updates the row directly. Every other credential family on this app has that
/// half (`backfill_provider_keys`, `backfill_booking_calendar_tokens`,
/// `backfill_integration_target_keys`, the webhook-endpoint secret) and the five Rust apps each run
/// a `seal_legacy_config_secrets` at boot — this row had neither, so a plaintext platform key could
/// sit in the clear for ever (kanban t_d1fcda7e; measured 2026-10-16: the live row was plaintext
/// until the panel's own PUT re-sealed it, and a planted plaintext field survived a restart on the
/// previous binary). This row is credential-bearing: it is the transport every workspace WITHOUT its
/// own SMTP sends through.
///
/// Same rule as those columns, so the two halves cannot disagree: a value the configured key already
/// opens is left exactly as it is — except one still sealed under the built-in legacy key, which is
/// re-keyed onto the configured one — and a value this deployment cannot open at all is reported and
/// LEFT ALONE rather than overwritten with a ciphertext of nothing. Idempotent (returns 0 on every
/// boot after the first) and never fatal: a mail credential must not stop the app booting — the
/// caller logs and carries on.
pub async fn seal_legacy_config_secrets(pool: &PgPool) -> Result<usize, crate::errors::AppError> {
    let raw: Option<Value> = sqlx::query_scalar("SELECT value FROM admin_settings WHERE key = $1")
        .bind(CONFIG_KEY)
        .fetch_optional(pool)
        .await?;
    let Some(row) = raw else {
        return Ok(0);
    };
    if !row.is_object() {
        return Ok(0);
    }

    let mut repaired = row.clone();
    let mut sealed = 0usize;
    let mut rekeyed = 0usize;
    let mut unreadable = 0usize;
    if let Some(obj) = repaired.as_object_mut() {
        for name in SECRET_FIELDS {
            let stored = obj
                .get(name)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if stored.is_empty()
                || crate::secret_box::opens_with_configured(platform_scope(), &stored)
            {
                continue;
            }
            // `open` never fails: an unprefixed value IS the legacy plaintext, and a prefixed one
            // this deployment cannot authenticate answers empty (counted, never overwritten).
            let plaintext = crate::secret_box::open(platform_scope(), &stored);
            if plaintext.is_empty() {
                unreadable += 1;
                tracing::warn!(
                    field = name,
                    "the stored platform mail credential is neither readable nor sealed here — left untouched"
                );
                continue;
            }
            match crate::secret_box::seal(platform_scope(), &plaintext) {
                Ok(out) => {
                    obj.insert(name.to_string(), Value::String(out));
                    if crate::secret_box::is_sealed(&stored) {
                        rekeyed += 1;
                    } else {
                        sealed += 1;
                    }
                }
                Err(e) => tracing::error!(
                    field = name,
                    error = %e,
                    "cannot seal the stored platform mail credential (fail closed) — left untouched"
                ),
            }
        }
    }

    if sealed + rekeyed == 0 {
        if unreadable > 0 {
            tracing::warn!(
                unreadable,
                "admin_settings.email: {} credential(s) could not be sealed",
                CONFIG_KEY
            );
        }
        return Ok(0);
    }

    // Only the credential field is rewritten: every other field of the row (provider, endpoint,
    // From, updated_by) is left byte-for-byte as the panel saved it.
    sqlx::query("UPDATE admin_settings SET value = $1::jsonb, updated_at = NOW() WHERE key = $2")
        .bind(&repaired)
        .bind(CONFIG_KEY)
        .execute(pool)
        .await?;
    tracing::warn!(
        sealed,
        rekeyed,
        unreadable,
        "admin_settings.email: sealed legacy plaintext credential(s) at rest"
    );
    Ok(sealed + rekeyed)
}

/// The stored row, OPENED (the credential back in plaintext, so a caller can hand it to a provider
/// and never an envelope). `None` when there is no row — or when the read failed, which is logged
/// and treated as "no row", so a database hiccup falls through to the environment instead of
/// taking mail down.
///
/// SERVICE SCOPE (migrations/287): the operator `email` row carries the inbound webhook bearer token
/// and is closed to every tenant scope, so this read runs as declared platform work even when the
/// caller is a tenant-triggered send. The platform transport is platform config, never tenant data.
pub async fn stored(pool: &PgPool) -> Option<Value> {
    crate::tenant_context::service(stored_inner(pool)).await
}

async fn stored_inner(pool: &PgPool) -> Option<Value> {
    let mut row: Value = sqlx::query_scalar::<_, Value>(
        "SELECT value FROM admin_settings WHERE key = $1",
    )
    .bind(CONFIG_KEY)
    .fetch_optional(pool)
    .await
    .inspect_err(|e| {
        tracing::warn!(
            error = %e,
            key = CONFIG_KEY,
            "admin_settings read failed — the platform mail transport falls back to the environment"
        )
    })
    .ok()
    .flatten()?;
    open_secrets(&mut row);
    Some(row)
}

/// The platform webhook token, CREATED if this install has none.
///
/// WHY (measured 2026-12-08): the provider's own webhook signing key is account-wide and visible
/// only in its dashboard, so a domain that never had it pasted can only be authenticated by the
/// token carried in the forward URL. That arm reads `webhook_token` from THIS row — and this row
/// had no such field at all, so `url_token_ok` compared against nothing and every delivery to a
/// keyless domain was refused (five fleet domains, including five `support@` inboxes that turn
/// mail into tickets, received nothing while the Mailgun route in front of them carried a token
/// the app would never accept). Worse, a panel save REBUILT the row from a fixed field list, so
/// a token that did exist was deleted by the next save.
///
/// A token is therefore minted here, once, and never regenerated: changing it would silently
/// break every forward URL already pointing at this install, so an existing value is returned
/// untouched. Callers only ever READ the result.
/// SERVICE SCOPE (migrations/287): the row it reads and may CREATE is the operator `email` row,
/// which is closed to every tenant scope. A domain or mailbox screen may call this from a tenant
/// request, and the token it returns is the PLATFORM forward credential — platform work by
/// definition, so the read and the mint both run as declared service work.
pub async fn ensure_webhook_token(pool: &PgPool) -> Option<String> {
    crate::tenant_context::service(ensure_webhook_token_inner(pool)).await
}

async fn ensure_webhook_token_inner(pool: &PgPool) -> Option<String> {
    if let Some(existing) = stored(pool)
        .await
        .as_ref()
        .and_then(|row| field(row, "webhook_token"))
        .filter(|t| t.len() >= 24)
    {
        return Some(existing);
    }
    // 64 lowercase hex characters from two v4 UUIDs — no extra dependency, and long enough that
    // `url_token_ok_for_inbound`'s 24-character floor can never mistake it for "not configured".
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let written = sqlx::query(
        "INSERT INTO admin_settings (key, value, description, updated_at)
         VALUES ($1, jsonb_build_object('webhook_token', $2::text), $3, NOW())
         ON CONFLICT (key) DO UPDATE
            SET value = jsonb_set(admin_settings.value, '{webhook_token}', to_jsonb($2::text), true),
                updated_at = NOW()",
    )
    .bind(CONFIG_KEY)
    .bind(&token)
    .bind(DESCRIPTION)
    .execute(pool)
    .await;
    match written {
        Ok(_) => {
            tracing::info!(
                "platform webhook token generated: the inbound receiver and the mail-events \
                 receiver can now authenticate a URL token (forward the provider's inbound route \
                 to <app>/api/v1/webhooks/mailgun/inbound?t=<token>)"
            );
            Some(token)
        }
        Err(e) => {
            tracing::warn!(error = %e, "could not store a platform webhook token");
            None
        }
    }
}

/// The operator's own alert address, stored beside the transport in the SAME `admin_settings.email`
/// row (`operator_alert_email`, set from the console's Email Provider card).
///
/// UNSET is a normal state and answers `None`: this code never invents a mailbox. A stored value
/// that could not be an address is treated as unset too — a send to it could only fail, and the
/// write path refuses such a value before it is ever stored.
///
/// WHY IT LIVES HERE: the person who can answer a support request is the operator, and the address
/// they can actually read is the one they entered in the panel that already edits the sender
/// (2026-11-09). Beside the transport means one save surface, one row, and no second place to drift.
pub async fn operator_alert_email(pool: &PgPool) -> Option<String> {
    let row = stored(pool).await?;
    field(&row, "operator_alert_email").filter(|a| plausible_address(a))
}

/// Which store carried the resolved transport. Reported on every surface that must SAY where mail
/// is going, so "the panel says configured" and "the send path has a credential" cannot disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Every field came from `EMAIL_*`.
    Environment,
    /// Every field came from the admin-editable row.
    Database,
    /// The row is filled in part; the rest came from `EMAIL_*`.
    Both,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Environment => "environment",
            Origin::Database => "database",
            Origin::Both => "database+environment",
        }
    }
}

/// The resolved platform transport, with the credential ready to hand to a provider.
#[derive(Debug, Clone)]
pub struct PlatformTransport {
    pub provider: String,
    pub url: String,
    pub api_key: String,
    /// The From identity as it will be sent: `Name <address>` when a name is configured.
    pub from: String,
    pub origin: Origin,
}

impl PlatformTransport {
    /// The transport as the delivery path takes it.
    pub fn mail(&self) -> PlatformMail {
        PlatformMail {
            url: self.url.clone(),
            api_key: self.api_key.clone(),
            from: self.from.clone(),
        }
    }

    /// The display form — never the key, never a digest of it: which store is carrying mail, the
    /// domain the endpoint sends through, and the From a receiver will see.
    pub fn view(&self) -> Value {
        json!({
            "provider": self.provider,
            "source": self.origin.as_str(),
            "domain": providers::domain_of(&self.url),
            "from": self.from,
            "api_url": self.url,
            "note": match self.origin {
                Origin::Database => "sending through the platform credential saved in this panel",
                Origin::Both => "sending through the saved platform credential, completed from the server environment",
                Origin::Environment => "sending through the server environment (EMAIL_API_URL / EMAIL_API_KEY / EMAIL_FROM) — save a credential here to take it over",
            }
        })
    }
}

/// Is a From identity a full `Name <address>` already?
fn address_of(identity: &str) -> Option<String> {
    let start = identity.find('<')?;
    let end = identity.find('>')?;
    if end <= start + 1 {
        return None;
    }
    Some(identity[start + 1..end].trim().to_string())
}

/// `Name <address>` when a name is configured, the bare address otherwise — and never a
/// double-wrapped `Name <Name <address>>` when the environment already carries a full identity.
fn compose_from(name: Option<&str>, address: &str) -> String {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) if !address.contains('<') => format!("{n} <{address}>"),
        _ => address.to_string(),
    }
}

/// Resolve the platform transport. `None` when neither store has a complete one — the missing
/// variables are named at ERROR level (names only, never values), which is what makes a
/// misconfiguration visible instead of a pile of undeliverable rows.
pub async fn resolved(pool: &PgPool) -> Option<PlatformTransport> {
    let row = stored(pool).await.unwrap_or_else(|| json!({}));
    let (env_url, env_key, env_from) = providers::platform_mail_env();

    let row_url = field(&row, "api_url");
    let row_key = field(&row, "api_key");
    let row_address = field(&row, "from_address");
    let row_name = field(&row, "from_name");
    let row_provider = field(&row, "provider");

    let url = row_url.clone().or(env_url);
    let api_key = row_key.clone().or(env_key);
    // The From can arrive as a bare address (our own shape) or as a full `Name <address>` identity
    // (what an operator tends to put in EMAIL_FROM). Never wrap the second one twice.
    let from = match (row_address.clone(), env_from) {
        (Some(address), _) => Some(compose_from(row_name.as_deref(), &address)),
        (None, Some(identity)) => Some(identity),
        (None, None) => None,
    };

    let (url, api_key, from) = match (url, api_key, from) {
        (Some(url), Some(api_key), Some(from)) => (url, api_key, from),
        (url, key, from) => {
            tracing::error!(
                email_api_url = url.is_some(),
                email_api_key = key.is_some(),
                email_from = from.is_some(),
                "{}: the platform mail transport is incomplete (admin panel → System Email, or EMAIL_API_URL / EMAIL_API_KEY / EMAIL_FROM)",
                providers::NOT_CONFIGURED_PREFIX
            );
            return None;
        }
    };

    let from_row = [row_url, row_key, row_address]
        .iter()
        .filter(|f| f.is_some())
        .count();
    let origin = match from_row {
        0 => Origin::Environment,
        3 => Origin::Database,
        _ => Origin::Both,
    };

    // Informational on this app (the delivery arm comes from the workspace's own provider), but a
    // stale or invented value in the row must not leak into a status payload as if it were real.
    let provider = match row_provider {
        Some(p) if is_supported_provider(&p) => p,
        Some(p) => {
            tracing::warn!(
                provider = %p,
                provider_used = DEFAULT_PROVIDER,
                "the stored platform email provider is not one this app's transport can carry — reporting the supported one"
            );
            DEFAULT_PROVIDER.to_string()
        }
        None => DEFAULT_PROVIDER.to_string(),
    };

    Some(PlatformTransport {
        provider,
        url,
        api_key,
        from,
        origin,
    })
}

/// The masked view of a stored row: presence, length and the non-credential fields ONLY.
///
/// The key itself is never here, and neither is a digest of it — a fingerprint is a brute-force
/// oracle for a short secret and the panel needs nothing more than "set / not set" to do its job.
/// `api_key_len` is stripped off the credential that is stored HERE (null when the row holds none),
/// so an operator can tell a whole paste from a truncated one without ever seeing the value.
pub fn masked_config(row: &Value) -> Value {
    let key = field(row, "api_key");
    json!({
        "provider": field(row, "provider").unwrap_or_else(|| DEFAULT_PROVIDER.to_string()),
        "api_url": field(row, "api_url"),
        "from_address": field(row, "from_address"),
        "from_name": field(row, "from_name"),
        // Not a credential: served back in full so the panel can show what it edits.
        "operator_alert_email": field(row, "operator_alert_email"),
        "api_key": if key.is_some() { MASK } else { "" },
        "api_key_set": key.is_some(),
        "api_key_len": key.map(|k| k.chars().count()),
    })
}

/// Presence (never values) of the environment fallback, so the panel can explain WHY mail still
/// flows when the row is empty — or why it does not when neither store is filled in.
pub fn env_view() -> Value {
    let (url, key, from) = providers::platform_mail_env();
    let from_address = from
        .as_deref()
        .map(|f| address_of(f).unwrap_or_else(|| f.to_string()));
    json!({
        "api_url_set": url.is_some(),
        "api_key_set": key.is_some(),
        "from_address": from_address,
    })
}
