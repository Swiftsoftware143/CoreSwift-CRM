//! The three slots, the sealed companion credentials, and the ONE active processor per workspace.
//!
//! Storage is the one the app already uses for provider credentials: `provider_keys`. The primary
//! secret is `api_key` (sealed per tenant by `secret_box`), and the companions a provider needs beside
//! it (Stripe's publishable key and webhook signing secret, NMI's tokenization key and signing key,
//! EPI's signing secret) are sealed ONE VALUE AT A TIME into `provider_keys.secrets`. A read never
//! returns either in clear: `api_key_masked` / `secrets_masked` are what the console gets, and the
//! plaintext only ever exists inside this process for the length of one provider call.

use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::Row;
use std::collections::BTreeMap;
use uuid::Uuid;

/// The card processors this app can hold, in the order the console shows them. A PLAN names one of
/// these (or none, to inherit the platform's); the PayPal rail is not a card processor and is never
/// offered as a plan's processor.
pub const PROVIDERS: [&str; 3] = ["stripe", "nmi", "epi"];

/// The second rail at the till (David, 2026-12-11). It holds its own credentials in the same
/// `provider_keys` table but is NOT selectable as a plan's card processor: a plan is priced and the
/// RAIL is chosen per purchase.
pub const PAYPAL: &str = "paypal";

/// The workspace that holds the PLATFORM's own provider keys (CoreSwift selling CoreSwift). A workspace
/// with no selection of its own inherits that selection, and a workspace with no key of its own may use
/// the platform's key FOR THE SAME PROCESSOR — never a different one.
pub const PLATFORM_TENANT_SLUG: &str = "swiftsoftware";

/// The buyer-facing console; also the base of the webhook addresses shown to the operator.
pub const DEFAULT_APP_URL: &str = "https://app.coreswiftcrm.com";

/// The refusal a checkout owes a buyer when no processor is set up. The card pins this sentence; it is
/// deliberately a sentence, not an error code, and it is used only where NOTHING was attempted.
pub const NOT_SET_UP: &str = "Payments are not set up for this workspace yet";

pub fn is_known(provider: &str) -> bool {
    PROVIDERS.contains(&provider)
}

/// Every provider a SLOT may exist for: the three card processors plus the PayPal rail.
pub fn is_known_slot(provider: &str) -> bool {
    is_known(provider) || provider == PAYPAL
}

pub fn provider_name(provider: &str) -> &'static str {
    match provider {
        "stripe" => "Stripe",
        "nmi" => "NMI",
        "epi" => "Electronic Payments (EPI)",
        "paypal" => "PayPal",
        _ => "That payment processor",
    }
}

/// A slot as this process holds it: plaintext secrets in memory, never serialised directly.
#[derive(Clone)]
pub struct Slot {
    pub provider: String,
    pub tenant_id: Uuid,
    /// The primary credential: Stripe secret key, NMI security key, EPI (m360) API key.
    pub api_key: String,
    /// Sealed-at-rest, decrypted here: publishable key / tokenization key / webhook signing secret.
    pub secrets: BTreeMap<String, String>,
    /// NON-SECRET companions only (NMI username, EPI terminal id, Stripe publishable key is kept sealed).
    pub metadata: Value,
    pub base_url: Option<String>,
    pub is_active: bool,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A slot must never leak its secrets through a `{:?}` in a log line.
        f.debug_struct("Slot")
            .field("provider", &self.provider)
            .field("tenant_id", &self.tenant_id)
            .field("api_key_len", &self.api_key.len())
            .field("secret_fields", &self.secrets.keys().collect::<Vec<_>>())
            .field("is_active", &self.is_active)
            .finish()
    }
}

impl Slot {
    /// Is this slot usable for checkout? A stored credential that the operator switched OFF is stored,
    /// not spendable.
    pub fn configured(&self) -> bool {
        self.is_active && !self.api_key.trim().is_empty()
    }

    pub fn secret(&self, field: &str) -> Option<&str> {
        self.secrets
            .get(field)
            .map(String::as_str)
            .filter(|v| !v.trim().is_empty())
    }

    pub fn masked_api_key(&self) -> String {
        crate::provider_keys::handlers::mask_key(&self.api_key)
    }

    /// What a read may show of the companion credentials: the same first-3/last-3 mask as `api_key`.
    pub fn masked_secrets(&self) -> Value {
        let mut out = Map::new();
        for (k, v) in &self.secrets {
            if !v.trim().is_empty() {
                out.insert(
                    k.clone(),
                    json!(crate::provider_keys::handlers::mask_key(v)),
                );
            }
        }
        Value::Object(out)
    }
}

fn jsonb(row: &sqlx::postgres::PgRow, column: &str) -> Value {
    row.get::<Option<Value>, _>(column).unwrap_or(json!({}))
}

/// One slot for one workspace, or `None` when the workspace never stored it.
pub async fn load(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    provider: &str,
) -> Result<Option<Slot>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT tenant_id, provider, api_key, secrets, metadata, base_url, COALESCE(is_active, true) AS is_active \
           FROM provider_keys WHERE tenant_id = $1 AND provider = $2",
    )
    .bind(tenant_id)
    .bind(provider)
    .fetch_optional(db)
    .await?;

    Ok(row.map(|r| {
        let tid: Uuid = r.get("tenant_id");
        let sealed_key: String = r.get("api_key");
        let sealed_secrets = jsonb(&r, "secrets");
        let mut secrets = BTreeMap::new();
        if let Value::Object(map) = sealed_secrets {
            for (field, stored) in map {
                if let Some(sealed) = stored.as_str() {
                    let plain = crate::secret_box::open(tid, sealed);
                    if !plain.trim().is_empty() {
                        secrets.insert(field, plain);
                    }
                }
            }
        }
        Slot {
            provider: r.get::<String, _>("provider"),
            tenant_id: tid,
            api_key: crate::secret_box::open(tid, &sealed_key),
            secrets,
            metadata: jsonb(&r, "metadata"),
            base_url: r
                .get::<Option<String>, _>("base_url")
                .map(|b| b.trim().to_string())
                .filter(|b| !b.is_empty()),
            is_active: r.get::<bool, _>("is_active"),
        }
    }))
}

/// The PLATFORM tenant id — the workspace whose plans this install sells.
///
/// CROSS-TENANT BY DESIGN, and therefore read under the SERVICE scope: a buyer's request is scoped
/// to the buyer's own workspace (`app.tenant_id`), and `tenants` is behind RLS, so a tenant-scoped
/// session sees NO row here. Without the service scope this answered `None` for every real buyer,
/// which silently switched both rails off exactly when a customer was at the till (measured
/// 2026-12-12 by scripts/dual-rail-paypal-stub-proof.py with a PayPal slot configured).
pub async fn platform_tenant(db: &sqlx::PgPool) -> Option<Uuid> {
    crate::tenant_context::service(async move {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM tenants WHERE slug = $1 LIMIT 1")
            .bind(PLATFORM_TENANT_SLUG)
            .fetch_optional(db)
            .await
            .ok()
            .flatten()
    })
    .await
}

/// The processor the PLATFORM chose, read in the service scope (see [`platform_tenant`]).
pub async fn platform_active(db: &sqlx::PgPool) -> Option<String> {
    let platform = platform_tenant(db).await?;
    crate::tenant_context::service(chosen_for(db, platform)).await
}

/// The PLATFORM's own slot for one processor, read in the service scope.
///
/// Deliberately narrow: one provider, the operator's row, nothing else. A caller in a tenant
/// request cannot see this row without it, which is why the platform fallback never resolved.
pub async fn load_platform(db: &sqlx::PgPool, provider: &str) -> Option<Slot> {
    let platform = platform_tenant(db).await?;
    crate::tenant_context::service(load(db, platform, provider))
        .await
        .ok()
        .flatten()
}

/// Which processors the PLATFORM has proved with a Test connection, read in the service scope.
pub async fn tested_processors_platform(db: &sqlx::PgPool) -> Vec<String> {
    let Some(platform) = platform_tenant(db).await else {
        return Vec::new();
    };
    crate::tenant_context::service(tested_processors(db, platform)).await
}

/// The processor one workspace chose for itself (no fallback). `None` = it never chose.
async fn chosen_for(db: &sqlx::PgPool, tenant_id: Uuid) -> Option<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT active_provider FROM payment_processor_settings WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .map(|p| p.trim().to_ascii_lowercase())
    .filter(|p| is_known(p))
}

/// The processor this workspace chose, falling back to the platform's own choice. `None` = nobody chose.
pub async fn active_for(db: &sqlx::PgPool, tenant_id: Uuid) -> Option<(String, &'static str)> {
    if let Some(p) = chosen_for(db, tenant_id).await {
        return Some((p, "workspace"));
    }
    if platform_tenant(db).await == Some(tenant_id) {
        return None;
    }
    platform_active(db).await.map(|p| (p, "platform"))
}

/// The one answer a checkout needs: WHICH processor, and the credential that will be used.
pub struct Resolved {
    pub provider: String,
    pub slot: Slot,
    /// `workspace` (its own key) or `platform` (the operator's key for the SAME processor).
    pub credential_source: &'static str,
}

/// Resolve the active processor and its credential for a workspace, or refuse IN WORDS.
///
/// Never falls back to a DIFFERENT processor: a workspace that chose NMI is never charged through a
/// Stripe key that happens to be lying around. That is the defect this function exists to prevent.
pub async fn resolve_for_checkout(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
) -> Result<Resolved, AppError> {
    let (provider, _setting_source) = active_for(db, tenant_id).await.ok_or_else(|| {
        AppError::ServiceUnavailable(format!(
            "{NOT_SET_UP}: no payment processor has been chosen for this workspace. Nothing was charged."
        ))
    })?;

    if let Some(slot) = load(db, tenant_id, &provider)
        .await?
        .filter(Slot::configured)
    {
        return Ok(Resolved {
            provider,
            slot,
            credential_source: "workspace",
        });
    }

    if let Some(platform) = platform_tenant(db).await {
        if platform != tenant_id {
            if let Some(slot) = load_platform(db, &provider).await.filter(Slot::configured) {
                return Ok(Resolved {
                    provider,
                    slot,
                    credential_source: "platform",
                });
            }
        }
    }

    Err(AppError::ServiceUnavailable(format!(
        "{NOT_SET_UP}: {} is the chosen processor but its keys are missing. Nothing was charged.",
        provider_name(&provider)
    )))
}

/// Resolve the credential for a NAMED processor — the one rule every money path uses.
///
/// Order: the PLATFORM's slot for that processor (the operator selling its own plans/booking deposits),
/// then the caller's own slot FOR THE SAME PROCESSOR. It never falls back to a different processor: a
/// purchase that names NMI is never charged through a Stripe key that happens to be lying around
/// (kanban t_d1a19cf8).
pub async fn resolve_slot(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    provider: &str,
) -> Result<(Slot, &'static str), AppError> {
    if !is_known_slot(provider) {
        return Err(AppError::BadRequest(
            "That is not a way to pay this app supports. Nothing was charged.".to_string(),
        ));
    }
    if let Some(slot) = load_platform(db, provider).await.filter(Slot::configured) {
        return Ok((slot, "platform"));
    }
    if let Some(slot) = load(db, tenant_id, provider)
        .await?
        .filter(Slot::configured)
    {
        return Ok((slot, "workspace"));
    }
    // A BUYER NEVER LEARNS THE GATEWAY (David, 2026-12-11): the sentence names the RAIL they pressed,
    // never the processor behind it.
    Err(AppError::ServiceUnavailable(if provider == PAYPAL {
        "PayPal is not open on this workspace yet, so no payment was taken. Nothing was charged."
            .to_string()
    } else {
        format!("{NOT_SET_UP}: the card rail has no working credentials. Nothing was charged.")
    }))
}

/// The persisted result of a Test connection: `Some(true)` = the last test PASSED, `Some(false)` = it
/// failed, `None` = this workspace never tested it.
pub async fn last_check(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    provider: &str,
) -> Option<(bool, chrono::DateTime<chrono::Utc>, String)> {
    sqlx::query_as(
        "SELECT ok, checked_at, message FROM payment_processor_checks \
          WHERE tenant_id = $1 AND provider = $2",
    )
    .bind(tenant_id)
    .bind(provider)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// Record what a Test connection just answered. Called by the test route, never by a purchase.
pub async fn save_check(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    provider: &str,
    ok: bool,
    message: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO payment_processor_checks (tenant_id, provider, ok, message, checked_at) \
         VALUES ($1, $2, $3, $4, NOW()) \
         ON CONFLICT (tenant_id, provider) DO UPDATE \
            SET ok = EXCLUDED.ok, message = EXCLUDED.message, checked_at = NOW()",
    )
    .bind(tenant_id)
    .bind(provider)
    .bind(ok)
    .bind(message.chars().take(400).collect::<String>())
    .execute(db)
    .await
    .map(|_| ())
}

/// The processors whose latest Test connection PASSED for this workspace, in catalogue order. The plan
/// editor offers exactly this list (kanban t_d1a19cf8).
pub async fn tested_processors(db: &sqlx::PgPool, tenant_id: Uuid) -> Vec<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT provider FROM payment_processor_checks \
          WHERE tenant_id = $1 AND ok = true ORDER BY checked_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default()
    .into_iter()
    .filter(|p| is_known(p))
    .collect()
}

/// `GET /api/payment-processors` — the three slots, their masked credentials, and which one is active.
pub async fn list_processors(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let active = active_for(&s.db, tenant_id).await;

    let catalogue = sqlx::query(
        "SELECT key, name, description, requires_base_url, requires_metadata, requires_secrets \
           FROM available_providers WHERE key = ANY($1)",
    )
    .bind(&PROVIDERS[..])
    .fetch_all(&s.db)
    .await?;

    let app = std::env::var("PUBLIC_APP_URL")
        .ok()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| DEFAULT_APP_URL.to_string());

    let mut items = Vec::new();
    for provider in PROVIDERS {
        let meta = catalogue
            .iter()
            .find(|r| r.get::<String, _>("key") == provider);
        let slot = load(&s.db, tenant_id, provider).await?;
        // THE TEST VERDICT (kanban t_d1a19cf8): the plan editor offers ONLY processors whose Test
        // connection has PASSED. Persisted by the test route, read here — the screen cannot offer a
        // processor nobody ever proved.
        let check = last_check(&s.db, tenant_id, provider).await;
        let (test_passed, tested_at, test_message) = match check {
            Some((ok, at, msg)) => (ok, Some(at), msg),
            None => (false, None, String::new()),
        };
        let (name, description, requires_base_url, requires_metadata, requires_secrets) = match meta
        {
            Some(r) => (
                r.get::<String, _>("name"),
                r.get::<Option<String>, _>("description")
                    .unwrap_or_default(),
                r.get::<Option<bool>, _>("requires_base_url")
                    .unwrap_or(false),
                jsonb(r, "requires_metadata"),
                jsonb(r, "requires_secrets"),
            ),
            None => (
                provider_name(provider).to_string(),
                String::new(),
                false,
                json!([]),
                json!([]),
            ),
        };
        items.push(json!({
            "provider": provider,
            "name": name,
            "description": description,
            "requires_base_url": requires_base_url,
            "requires_metadata": requires_metadata,
            "requires_secrets": requires_secrets,
            "configured": slot.as_ref().map(Slot::configured).unwrap_or(false),
            "enabled": slot.as_ref().map(|sl| sl.is_active).unwrap_or(false),
            "api_key_masked": slot.as_ref().map(Slot::masked_api_key).unwrap_or_default(),
            "secrets_masked": slot.as_ref().map(Slot::masked_secrets).unwrap_or_else(|| json!({})),
            "metadata": slot.as_ref().map(|sl| sl.metadata.clone()).unwrap_or_else(|| json!({})),
            "base_url": slot.as_ref().and_then(|sl| sl.base_url.clone()),
            "active": active.as_ref().map(|(a, _)| a == provider).unwrap_or(false),
            "test_passed": test_passed,
            "tested_at": tested_at,
            "test_message": test_message,
            "webhook_url": format!("{}/api/payment-webhooks/{}", app.trim_end_matches('/'), provider),
        }));
    }

    Ok(Json(json!({
        "active": active.as_ref().map(|(a, _)| a.clone()),
        "active_source": active.as_ref().map(|(_, src)| *src),
        "not_configured_sentence": NOT_SET_UP,
        "count": items.len(),
        "items": items,
    })))
}

#[derive(Debug, Deserialize)]
pub struct SetActiveRequest {
    pub provider: String,
}

/// `PUT /api/payment-processors` — choose THE processor checkout uses. A setting, not a deploy.
///
/// Refused unless that slot is actually configured: choosing an empty slot would silently turn card
/// payments off, and the operator would find out from a buyer.
pub async fn set_active(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<SetActiveRequest>,
) -> ApiResult<Json<Value>> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let provider = req.provider.trim().to_ascii_lowercase();
    if !is_known(&provider) {
        return Err(AppError::BadRequest(
            "Choose one of: stripe, nmi, epi. Nothing was changed.".to_string(),
        ));
    }

    let slot = load(&s.db, tenant_id, &provider)
        .await?
        .filter(Slot::configured)
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} is not connected on this workspace yet: paste its keys first, then choose it. \
                 Nothing was changed.",
                provider_name(&provider)
            ))
        })?;

    sqlx::query(
        "INSERT INTO payment_processor_settings (tenant_id, active_provider, updated_at) \
         VALUES ($1, $2, NOW()) \
         ON CONFLICT (tenant_id) DO UPDATE \
            SET active_provider = EXCLUDED.active_provider, updated_at = NOW()",
    )
    .bind(tenant_id)
    .bind(&provider)
    .execute(&s.db)
    .await?;

    // The row above is the setting; this line is what makes a switch visible in the log beside the
    // receiver's own 409 (which names the active processor).
    tracing::info!(
        tenant = %tenant_id,
        processor = %provider,
        masked_key = %slot.masked_api_key(),
        "active payment processor switched"
    );

    Ok(Json(json!({
        "active": provider,
        "active_source": "workspace",
        "configured": true,
    })))
}

/// Every workspace that has a signing secret for this provider, with that secret decrypted.
///
/// A provider's shared endpoint has no tenant in the URL, so the tenant is identified by WHOSE secret
/// verifies the signature — the same rule Stripe's own multi-tenant relays use. Bounded by the number
/// of workspaces that configured the processor (a handful), and each row is sealed at rest.
pub struct Candidate {
    pub tenant_id: Uuid,
    pub signing_secret: String,
}

pub async fn signing_candidates(
    db: &sqlx::PgPool,
    provider: &str,
) -> Result<Vec<Candidate>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT tenant_id, secrets->>'webhook_signing_secret' AS sealed \
           FROM provider_keys \
          WHERE provider = $1 AND COALESCE(is_active, true) \
            AND COALESCE(secrets->>'webhook_signing_secret', '') <> ''",
    )
    .bind(provider)
    .fetch_all(db)
    .await?;

    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let tenant_id: Uuid = r.get("tenant_id");
            let sealed: Option<String> = r.get("sealed");
            let secret = crate::secret_box::open(tenant_id, sealed.as_deref().unwrap_or_default());
            if secret.trim().is_empty() {
                None
            } else {
                Some(Candidate {
                    tenant_id,
                    signing_secret: secret,
                })
            }
        })
        .collect())
}

/// Record a VERIFIED event. Answers `false` when this exact delivery was already stored (a replay).
///
/// Nothing here changes money: an event is evidence, not an instruction.
#[allow(clippy::too_many_arguments)]
pub async fn record_event(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    provider: &str,
    event_id: Option<&str>,
    event_type: Option<&str>,
    replay_key: Option<&str>,
    payload: &Value,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "INSERT INTO payment_webhook_events \
             (tenant_id, provider, event_id, event_type, signature_verified, replay_key, payload) \
         VALUES ($1, $2, $3, $4, true, $5, $6) \
         ON CONFLICT (tenant_id, provider, replay_key) WHERE replay_key IS NOT NULL DO NOTHING",
    )
    .bind(tenant_id)
    .bind(provider)
    .bind(event_id)
    .bind(event_type)
    .bind(replay_key)
    .bind(payload)
    .execute(db)
    .await?;

    Ok(result.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(provider: &str, key: &str) -> Slot {
        Slot {
            provider: provider.to_string(),
            tenant_id: Uuid::from_u128(1),
            api_key: key.to_string(),
            secrets: BTreeMap::new(),
            metadata: json!({}),
            base_url: None,
            is_active: true,
        }
    }

    #[test]
    fn a_disabled_or_empty_slot_is_not_configured() {
        let mut s = slot("stripe", "sk_test_abc123");
        assert!(s.configured());
        s.is_active = false;
        assert!(!s.configured());
        let empty = slot("nmi", "  ");
        assert!(!empty.configured());
    }

    #[test]
    fn a_debug_line_never_carries_a_secret() {
        let mut s = slot("stripe", "sk_live_supersecretvalue");
        s.secrets
            .insert("webhook_signing_secret".into(), "whsec_topsecret".into());
        let printed = format!("{s:?}");
        assert!(!printed.contains("supersecretvalue"));
        assert!(!printed.contains("topsecret"));
        assert!(printed.contains("api_key_len"));
    }

    #[test]
    fn masked_values_keep_only_three_characters_each_side() {
        let mut s = slot("nmi", "abcdefghijkl");
        s.secrets
            .insert("tokenization_key".into(), "0123456789".into());
        assert_eq!(s.masked_api_key(), "abc...jkl");
        assert_eq!(
            s.masked_secrets()
                .get("tokenization_key")
                .and_then(|v| v.as_str()),
            Some("012...789")
        );
        assert_eq!(provider_name("epi"), "Electronic Payments (EPI)");
        assert!(is_known("stripe") && is_known("nmi") && is_known("epi"));
        assert!(!is_known("mintbird"));
    }
}
