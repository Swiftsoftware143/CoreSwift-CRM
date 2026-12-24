//! Telnyx fleet account — the operator's half (kanban t_e2017eb0, t_5fe3ab07).
//!
//! `GET  /api/admin/telnyx-config` — inbound-verification readiness PLUS the shared fleet account:
//!                                   whether the fleet API key is stored (masked), and the messaging
//!                                   profile every fleet text leaves through.
//! `PUT  /api/admin/telnyx-config` — save or clear the account's Ed25519 public key, save or clear
//!                                   the FLEET Telnyx API key, set/clear the messaging profile id.
//!
//! WHY. Two credentials make SMS work on the shared fleet account (one Telnyx account carries
//! every workspace that has not brought its own key):
//!
//!   * the **API key** — sealed (`enc:v1:`) into `provider_keys` under `scope = 'platform'`
//!     (migration 315). `telnyx_config.api_key` was retired empty by migration 283 because a global
//!     row carries no tenant id to seal against, which left the fleet account with nowhere to
//!     live; the per-tenant credential store is where every other provider key lives.
//!   * the **account Ed25519 public key** — the inbound receivers' credential. Both public Telnyx
//!     receivers fail CLOSED while it is unset, so inbound SMS and voice cannot work; this panel
//!     stores it (and derives it from Telnyx when a new fleet API key is saved and no key is set).
//!
//! Platform-operator only: the route sits on `admin_actions::router`'s protected branch, which
//! carries `require_platform_admin_middleware` on the ROUTER (so a route added here cannot ship
//! ungated). A tenant `owner` gets 403.

use axum::{extract::State, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::errors::AppError;
use crate::telnyx::handlers::{platform_workspace_id, resolve_signing_key, validate_public_key};
use crate::AppState;

/// Where Telnyx delivers inbound SMS and delivery receipts for this app. Fixed by the served
/// domain (the same `https://app.coreswiftcrm.com` other files name), and it is the URL the
/// messaging profile is pointed at when the fleet account is saved.
pub const INBOUND_WEBHOOK_URL: &str = "https://app.coreswiftcrm.com/api/telnyx/sms-webhook";

/// The writable half of the panel.
///
/// Every field is optional and "absent" means "leave it alone", so saving the panel for one reason
/// can never wipe another value; a field sent as `""` CLEARS that value. A console that round-trips
/// the mask it was shown means "keep it", never "overwrite the secret with the mask".
#[derive(Debug, Deserialize)]
pub struct UpdateSigningKey {
    #[serde(default)]
    pub public_key: Option<String>,
    #[serde(default)]
    pub clear_public_key: Option<bool>,
    /// The shared fleet Telnyx API key (sealed into provider_keys, scope='platform').
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: Option<bool>,
    /// The messaging profile every fleet text leaves through. `""` clears it.
    #[serde(default)]
    pub messaging_profile_id: Option<String>,
    /// The voice / connection profile id. `""` clears it.
    #[serde(default)]
    pub profile_id: Option<String>,
}

/// A short, non-reversible-looking preview of a stored key, for the panel.
fn preview(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 12 {
        return Some(format!("{}…", chars.iter().collect::<String>()));
    }
    let head: String = chars.iter().take(6).collect();
    let tail: String = chars.iter().skip(chars.len() - 4).collect();
    Some(format!("{head}…{tail}"))
}

/// The one active global row: `(id, public_key, messaging_profile_id, profile_id)`.
type GlobalRow = (Uuid, String, Option<String>, Option<String>);

async fn global_row(state: &AppState) -> Result<Option<GlobalRow>, AppError> {
    let row: Option<GlobalRow> = sqlx::query_as(
        "SELECT id, public_key, messaging_profile_id, profile_id \
           FROM telnyx_config WHERE is_active = true LIMIT 1",
    )
    .fetch_optional(&state.db)
    .await?;
    Ok(row)
}

/// The stored public key on the row the receivers read (the active global config row).
async fn stored_key(state: &AppState) -> Result<Option<String>, AppError> {
    Ok(global_row(state)
        .await?
        .map(|(_, key, _, _)| key.trim().to_string())
        .filter(|k| !k.is_empty()))
}

/// The fleet credential as the panel may see it: whether it is stored, and a MASK of it.
async fn fleet_state(state: &AppState) -> Result<Value, AppError> {
    let row: Option<(Uuid, String, Value)> = sqlx::query_as(
        "SELECT tenant_id, api_key, metadata FROM provider_keys \
          WHERE provider = 'telnyx' AND scope = 'platform' AND is_active = true LIMIT 1",
    )
    .fetch_optional(&state.db)
    .await?;
    let Some((owner, stored, metadata)) = row else {
        return Ok(json!({
            "api_key_set": false,
            "api_key_masked": Value::Null,
            "mode": "none",
        }));
    };
    let plain = crate::secret_box::open(owner, &stored);
    Ok(json!({
        "api_key_set": !plain.trim().is_empty(),
        "api_key_masked": if plain.trim().is_empty() { Value::Null } else { json!(crate::provider_keys::handlers::mask_key(&plain)) },
        "mode": if plain.trim().is_empty() { "none" } else { "platform" },
        "metadata": metadata,
    }))
}

/// Ask Telnyx for the account's webhook signing key (its own `GET /v2/public_key`). Best effort:
/// a failure is reported, never fatal, because the key can always be pasted by hand.
async fn derive_public_key(api_base: &str, api_key: &str) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .map_err(|e| format!("could not build the HTTP client: {e}"))?;
    let answer = client
        .get(format!("{api_base}/v2/public_key"))
        .header("Authorization", format!("Bearer {api_key}"))
        .send()
        .await
        .map_err(|e| format!("could not reach Telnyx to read the account public key: {e}"))?;
    let status = answer.status().as_u16();
    let body: Value = answer.json().await.unwrap_or(Value::Null);
    // Telnyx's live answer is `{"data":{"public":"<base64>"}}` (GET /v2/public_key, measured
    // 2026-12-24); the `public_key` pointers stay for older/stubbed shapes.
    let candidate = body
        .pointer("/data/public")
        .or_else(|| body.pointer("/data/public_key"))
        .or_else(|| body.pointer("/data/0/public_key"))
        .or_else(|| body.pointer("/public_key"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if candidate.is_empty() {
        return Err(format!(
            "Telnyx answered HTTP {status} without a public key this app recognises; paste the \
             account public key from Telnyx Mission Control into the signing key field instead"
        ));
    }
    validate_public_key(candidate)
}

/// Point the messaging profile's webhook at this app (kanban t_5fe3ab07).
///
/// Inbound SMS and delivery receipts only reach CoreSwift if Telnyx knows where to send them. The
/// operator saves the fleet account once; this makes the profile's `webhook_url` that address,
/// instead of leaving a second hand-edit in Telnyx Mission Control as the one step nobody
/// remembers. Best effort and idempotent: a failure is reported, never fatal.
async fn point_profile_webhook(
    api_base: &str,
    api_key: &str,
    profile_id: &str,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("could not build the HTTP client: {e}"))?;
    let answer = client
        .patch(format!("{api_base}/v2/messaging_profiles/{profile_id}"))
        .header("Authorization", format!("Bearer {api_key}"))
        .json(&json!({
            "webhook_url": INBOUND_WEBHOOK_URL,
            "webhook_api_version": "2",
            "webhook_failover_url": "",
        }))
        .send()
        .await
        .map_err(|e| format!("could not reach Telnyx to set the messaging profile webhook: {e}"))?;
    let status = answer.status();
    if status.is_success() {
        return Ok(());
    }
    let body: Value = answer.json().await.unwrap_or(Value::Null);
    let detail = body
        .pointer("/errors/0/detail")
        .or_else(|| body.pointer("/errors/0/title"))
        .and_then(|v| v.as_str())
        .unwrap_or("no detail from Telnyx");
    Err(format!(
        "Telnyx answered HTTP {} when the messaging profile webhook was set ({detail})",
        status.as_u16()
    ))
}

async fn payload(state: &AppState) -> Result<Value, AppError> {
    let stored = stored_key(state).await?;
    let (effective, source) =
        resolve_signing_key(state.config.telnyx_public_key.as_deref(), &state.db).await?;
    let env_set = state
        .config
        .telnyx_public_key
        .as_deref()
        .map(str::trim)
        .map(|k| !k.is_empty())
        .unwrap_or(false);
    let note = if effective.is_some() {
        if env_set {
            "Inbound verification is ON, using the key in the server environment (TELNYX_PUBLIC_KEY). A key saved here is ignored while the environment carries one."
        } else {
            "Inbound verification is ON, using the key saved from this panel. Real Telnyx deliveries can now be applied."
        }
    } else {
        "Inbound verification is OFF: both Telnyx receivers answer 503 telnyx_verification_not_configured and apply nothing. Paste the account's Ed25519 public key from Telnyx Mission Control to turn it on."
    };
    let global = global_row(state).await?;
    let (messaging_profile_id, profile_id) = match &global {
        Some((_, _, mp, pf)) => (mp.clone(), pf.clone()),
        None => (None, None),
    };
    Ok(json!({
        "configured": effective.is_some(),
        "source": source.as_str(),
        "env_set": env_set,
        "stored_public_key_set": stored.is_some(),
        "public_key_preview": preview(stored.as_deref().unwrap_or("")),
        "receivers": ["POST /api/telnyx/webhook", "POST /api/telnyx/sms-webhook"],
        "inbound_webhook_url": INBOUND_WEBHOOK_URL,
        "note": note,
        "fleet": fleet_state(state).await?,
        "messaging_profile_id": messaging_profile_id,
        "profile_id": profile_id,
    }))
}

pub async fn get_config(State(state): State<AppState>) -> Result<Json<Value>, AppError> {
    Ok(Json(payload(&state).await?))
}

pub async fn update_config(
    State(state): State<AppState>,
    Json(req): Json<UpdateSigningKey>,
) -> Result<Json<Value>, AppError> {
    let existing = global_row(&state).await?;
    let stored_pk = existing
        .as_ref()
        .map(|(_, k, _, _)| k.trim().to_string())
        .unwrap_or_default();
    let env_set = state
        .config
        .telnyx_public_key
        .as_deref()
        .map(str::trim)
        .map(|k| !k.is_empty())
        .unwrap_or(false);

    // ---- 1. the fleet API key (sealed into provider_keys, scope='platform') -------------------
    let fleet_now = {
        let row: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT tenant_id, api_key FROM provider_keys \
              WHERE provider = 'telnyx' AND scope = 'platform' LIMIT 1",
        )
        .fetch_optional(&state.db)
        .await?;
        row
    };
    let fleet_plain_now = fleet_now
        .as_ref()
        .map(|(owner, stored)| crate::secret_box::open(*owner, stored))
        .unwrap_or_default();
    let fleet_mask_now = if fleet_plain_now.trim().is_empty() {
        None
    } else {
        Some(crate::provider_keys::handlers::mask_key(&fleet_plain_now))
    };

    let submitted_api_key = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    // A console that posts back the mask it was shown means "keep it".
    let submitted_api_key = submitted_api_key.filter(|k| Some(k.clone()) != fleet_mask_now);

    let mut new_key_plain: Option<String> = None;
    let mut key_note: Option<&'static str> = None;

    if req.clear_api_key.unwrap_or(false) {
        let done = sqlx::query(
            "DELETE FROM provider_keys WHERE provider = 'telnyx' AND scope = 'platform'",
        )
        .execute(&state.db)
        .await?;
        tracing::info!(
            rows = done.rows_affected(),
            "fleet Telnyx API key CLEARED from the admin console"
        );
        key_note = Some("The fleet Telnyx API key was cleared.");
    } else if let Some(supplied) = submitted_api_key {
        let owner = platform_workspace_id(&state.db).await?.ok_or_else(|| {
            AppError::Validation(
                "No platform workspace (swiftsoftware) exists in this database, so the fleet key has \
                 no account to be sealed under and nothing was saved."
                    .into(),
            )
        })?;
        // The platform workspace holds the platform row; if it ALSO holds an ordinary workspace
        // Telnyx key, the unique (tenant_id, provider) constraint would turn one into the other.
        let existing_scope: Option<String> = sqlx::query_scalar(
            "SELECT scope FROM provider_keys WHERE tenant_id = $1 AND provider = 'telnyx'",
        )
        .bind(owner)
        .fetch_optional(&state.db)
        .await?;
        if existing_scope.as_deref() == Some("tenant") {
            return Err(AppError::Validation(
                "The platform workspace holds its own workspace Telnyx key, so the fleet key cannot \
                 be stored beside it. Remove that workspace key first (Provider Keys), then save \
                 the fleet key here."
                    .into(),
            ));
        }
        let sealed = crate::secret_box::seal(owner, &supplied)?;
        sqlx::query(
            "INSERT INTO provider_keys (tenant_id, provider, api_key, metadata, is_active, scope) \
             VALUES ($1, 'telnyx', $2, '{}'::jsonb, true, 'platform') \
             ON CONFLICT (tenant_id, provider) DO UPDATE \
                SET api_key = EXCLUDED.api_key, is_active = true, scope = 'platform', updated_at = NOW()",
        )
        .bind(owner)
        .bind(&sealed)
        .execute(&state.db)
        .await?;
        tracing::info!(
            "fleet Telnyx API key SAVED from the admin console (sealed, scope=platform, owner={})",
            owner
        );
        new_key_plain = Some(supplied);
        key_note = Some("The fleet Telnyx API key was saved (sealed at rest).");
    }

    // ---- 2. the Ed25519 public key (or derive it from Telnyx) --------------------------------
    let submitted_pk = req
        .public_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut new_pk = if req.clear_public_key.unwrap_or(false) {
        String::new()
    } else if let Some(supplied) = submitted_pk {
        if Some(supplied.clone()) == preview(&stored_pk) {
            stored_pk.clone()
        } else {
            validate_public_key(&supplied).map_err(AppError::Validation)?
        }
    } else {
        stored_pk.clone()
    };

    let mut derived_note: Option<String> = None;
    // Never derive while the operator is CLEARING something: a cleared signing key stays cleared,
    // and a cleared fleet key has nothing left to derive from (kanban t_5fe3ab07 — this arm used to
    // re-store the account key right after `clear_public_key`, leaving inbound verification ON on a
    // deployment whose operator had just turned it off).
    let clearing = req.clear_public_key.unwrap_or(false) || req.clear_api_key.unwrap_or(false);
    if new_pk.is_empty() && !env_set && !clearing {
        // A new fleet key was just saved (or one is stored and the signing key is still missing):
        // ask Telnyx for the account public key, so inbound verification comes up with no second
        // paste. Best effort — a failure is reported, the panel stays usable.
        let key_to_ask = new_key_plain
            .clone()
            .or_else(|| (!fleet_plain_now.trim().is_empty()).then(|| fleet_plain_now.clone()));
        if let Some(api_key) = key_to_ask {
            match derive_public_key(&state.config.telnyx_api_base, &api_key).await {
                Ok(derived) => {
                    new_pk = derived;
                    derived_note = Some(
                        "The account's signing key was read from Telnyx and saved.".to_string(),
                    );
                }
                Err(reason) => {
                    derived_note = Some(format!(
                        "The account's signing key could not be read from Telnyx ({reason}). Paste it below to turn inbound verification on."
                    ));
                }
            }
        }
    }

    // ---- 3. the messaging profile id / voice profile id (non-secret global row) ---------------
    let (cur_mp, cur_pf) = match &existing {
        Some((_, _, mp, pf)) => (mp.clone(), pf.clone()),
        None => (None, None),
    };
    let next_mp = match req.messaging_profile_id.as_deref().map(str::trim) {
        Some("") => None,
        Some(v) => Some(v.to_string()),
        None => cur_mp,
    };
    let next_pf = match req.profile_id.as_deref().map(str::trim) {
        Some("") => None,
        Some(v) => Some(v.to_string()),
        None => cur_pf,
    };

    match existing.map(|(id, _, _, _)| id) {
        Some(id) => {
            sqlx::query(
                "UPDATE telnyx_config \
                    SET public_key = $1, messaging_profile_id = $2, profile_id = $3, updated_at = NOW() \
                  WHERE id = $4",
            )
            .bind(&new_pk)
            .bind(&next_mp)
            .bind(&next_pf)
            .bind(id)
            .execute(&state.db)
            .await?;
        }
        None => {
            sqlx::query(
                "INSERT INTO telnyx_config (id, public_key, messaging_profile_id, profile_id, is_active, created_at, updated_at) \
                 VALUES ($1, $2, $3, $4, true, NOW(), NOW())",
            )
            .bind(Uuid::new_v4())
            .bind(&new_pk)
            .bind(&next_mp)
            .bind(&next_pf)
            .execute(&state.db)
            .await?;
        }
    }

    tracing::info!(
        "Telnyx inbound signing key {} from the admin console",
        if new_pk.is_empty() {
            "CLEARED"
        } else {
            "saved"
        }
    );

    // ---- 4. point the messaging profile's webhooks at this app --------------------------------
    let mut webhook_note: Option<String> = None;
    match (
        next_mp.as_deref(),
        new_key_plain
            .as_deref()
            .or(Some(fleet_plain_now.as_str()))
            .filter(|k| !k.trim().is_empty()),
    ) {
        (Some(profile_id), Some(api_key)) => {
            match point_profile_webhook(&state.config.telnyx_api_base, api_key, profile_id).await {
                Ok(()) => {
                    webhook_note = Some(format!(
                        "Telnyx's messaging profile now sends inbound SMS and delivery receipts to {INBOUND_WEBHOOK_URL}."
                    ));
                }
                Err(reason) => {
                    webhook_note = Some(format!(
                        "The messaging profile webhook was NOT set: {reason}"
                    ))
                }
            }
        }
        (None, _) => {
            webhook_note = Some(
                "Save the messaging profile ID to point Telnyx's webhooks at this app.".to_string(),
            )
        }
        _ => {}
    }

    let mut answer = payload(&state).await?;
    if let Some(obj) = answer.as_object_mut() {
        obj.insert("key_note".to_string(), json!(key_note));
        obj.insert("derived_note".to_string(), json!(derived_note));
        obj.insert("webhook_note".to_string(), json!(webhook_note));
    }
    Ok(Json(answer))
}
