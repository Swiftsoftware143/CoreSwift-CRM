//! Telnyx integration handlers.
//!
//! Ported from MissedCall Respondr with adaptations for CoreSwift's:
//! - Claims model (sub=user_id, aid=tenant_id)
//! - sqlx 0.8 (uses PgPool directly)
//! - AppState (uses `state.db` instead of `state.pool`)
//! - Existing communications/providers.rs for outbound SMS
//! - Existing billing system for credit management

use axum::{
    body::Bytes,
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use super::verify;
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;

/// One log line per refused Telnyx delivery, at ERROR when the refusal is this deployment's own
/// (a missing/unreadable `TELNYX_PUBLIC_KEY` means inbound SMS and voice cannot work at all, and a
/// silent receiver is the failure mode that started this card).
fn log_telnyx_refusal(receiver: &str, rejection: &verify::TelnyxRejection) {
    if rejection.is_configuration() {
        tracing::error!(
            "Telnyx {} webhook REFUSED nothing applied: {} — {}",
            receiver,
            rejection.reason,
            rejection.detail
        );
    } else {
        tracing::warn!(
            "Telnyx {} webhook refused: {} — {}",
            receiver,
            rejection.reason,
            rejection.detail
        );
    }
}

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

/// TelnyxConfig — global, single-row config for the platform-wide Telnyx account.
#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct TelnyxConfig {
    pub id: Uuid,
    pub api_key: String,
    pub profile_id: Option<String>,
    pub messaging_profile_id: Option<String>,
    pub webhook_secret: Option<String>,
    pub is_active: bool,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// TelnyxNumber — a phone number purchased via Telnyx, scoped to a tenant.
#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct TelnyxNumber {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub phone_number: String,
    pub friendly_name: Option<String>,
    pub provider: String,
    pub capabilities: Value,
    pub is_active: bool,
    pub telnyx_connection_id: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// OutboundSms — record of an outbound SMS sent via Telnyx.
#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct OutboundSms {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub from_number: String,
    pub to_number: String,
    pub body: String,
    pub status: String,
    pub telnyx_message_id: Option<String>,
    pub error_message: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

// Request / response types

#[derive(Debug, Deserialize)]
pub struct SendSmsRequest {
    pub from: String,
    pub to: String,
    pub body: String,
    /// What this text is for, in the shared consent layer's vocabulary: `service` (a reply or a
    /// notice) or `marketing` (anything promotional). Absent reads as `marketing` — the stricter
    /// question — so an API caller that does not say gets the promotional check (kanban t_d9573c38).
    #[serde(default)]
    pub purpose: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TelnyxConfigUpdate {
    pub api_key: String,
    pub profile_id: Option<String>,
    pub messaging_profile_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PurchaseNumberRequest {
    pub number: String,
    #[serde(default)]
    pub friendly_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AvailableNumbersQuery {
    pub filter: Option<String>,
    pub limit: Option<i64>,
}

// Telnyx webhook types

#[derive(Debug, Deserialize)]
pub struct TelnyxWebhookPayload {
    pub data: Option<TelnyxWebhookData>,
    pub meta: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct TelnyxWebhookData {
    pub event_type: Option<String>,
    pub id: Option<String>,
    pub occurred_at: Option<String>,
    pub payload: Option<TelnyxWebhookEventPayload>,
}

#[derive(Debug, Deserialize)]
pub struct TelnyxWebhookEventPayload {
    pub call_control_id: Option<String>,
    pub connection_id: Option<String>,
    pub call_leg_id: Option<String>,
    pub call_session_id: Option<String>,
    pub client_state: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub direction: Option<String>,
    pub state: Option<String>,
    pub start_time: Option<String>,
    pub sip_source_ip: Option<String>,
    #[serde(default)]
    pub digits: Option<String>,
    #[serde(default)]
    pub text: Option<String>, // SMS body
    #[serde(default)]
    pub messaging_profile_id: Option<String>,
    #[serde(default)]
    pub message_type: Option<String>,
    #[serde(default)]
    pub encoding: Option<String>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Mask an API key for logging / display (keep first 3 + last 3 chars).
fn mask_key(key: &str) -> String {
    if key.len() <= 8 {
        return format!("{}...", &key[..3.min(key.len())]);
    }
    let prefix = &key[..3];
    let suffix = &key[key.len() - 3..];
    format!("{}...{}", prefix, suffix)
}

/// Fetch the global Telnyx config row.
///
/// The row is the DEPLOYMENT's fallback credential, not a customer's data, and since migrations/288
/// it is service-only under RLS. Callers live inside tenant-scoped requests (a workspace sending
/// through the platform key), so the read is wrapped in the declared Service scope: the credential
/// is used on the workspace's behalf without the row becoming visible to that workspace's scope.
async fn get_global_config(db: &sqlx::PgPool) -> Result<Option<TelnyxConfig>, AppError> {
    let config = crate::tenant_context::service(async {
        sqlx::query_as::<_, TelnyxConfig>(
            "SELECT * FROM telnyx_config WHERE is_active = true LIMIT 1",
        )
        .fetch_optional(db)
        .await
    })
    .await?;
    Ok(config)
}

// ---------------------------------------------------------------------------
// The inbound signing key — where the receivers get it (kanban t_e2017eb0)
// ---------------------------------------------------------------------------

/// Length of a raw Ed25519 public key, in bytes. The only length Telnyx issues.
pub const ED25519_PUBLIC_KEY_LEN: usize = 32;

/// Which credential the inbound receivers verify a delivery against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigningKeySource {
    /// `TELNYX_PUBLIC_KEY` in the deploy environment. WINS whenever it is set.
    Env,
    /// `telnyx_config.public_key`, saved from the admin console's Telnyx panel.
    Config,
    /// Neither: both receivers refuse every delivery `503 telnyx_verification_not_configured`.
    None,
}

impl SigningKeySource {
    pub fn as_str(self) -> &'static str {
        match self {
            SigningKeySource::Env => "env",
            SigningKeySource::Config => "config",
            SigningKeySource::None => "none",
        }
    }
}

/// The key the inbound receivers must verify against, and where it came from.
///
/// ENV FIRST, then the operator row (fleet parity with MissedCall Respondr, kanban t_38b352f8 /
/// t_e2017eb0). A deployment that sets `TELNYX_PUBLIC_KEY` behaves exactly as before and — because
/// the stored value is only read when the environment carries none — pays no database read on the
/// delivery path at all. Both empty is the pre-existing posture: `None`, which the receivers answer
/// `503 telnyx_verification_not_configured`.
///
/// A database error is propagated rather than swallowed: refusing a delivery because the stored key
/// could not be read is failing CLOSED, and Telnyx retries a non-2xx delivery.
pub async fn resolve_signing_key(
    env_key: Option<&str>,
    db: &sqlx::PgPool,
) -> Result<(Option<String>, SigningKeySource), AppError> {
    if let Some(key) = env_key.map(str::trim).filter(|k| !k.is_empty()) {
        return Ok((Some(key.to_string()), SigningKeySource::Env));
    }
    let stored: Option<String> =
        sqlx::query_scalar("SELECT public_key FROM telnyx_config WHERE is_active = true LIMIT 1")
            .fetch_optional(db)
            .await?;
    let stored = stored
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty());
    match stored {
        Some(key) => Ok((Some(key), SigningKeySource::Config)),
        None => Ok((None, SigningKeySource::None)),
    }
}

/// Validate an operator-supplied account signing key, returning the value to store.
///
/// Refused HERE rather than at the first delivery: a value that cannot be a 32-byte Ed25519 key
/// would leave the receivers answering `503 telnyx_public_key_invalid` on every call, which looks
/// like a Telnyx fault and is not. The sentence names the field, what was decoded, and where the
/// value comes from.
pub fn validate_public_key(raw: &str) -> Result<String, String> {
    use base64::Engine as _;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("public_key is empty".to_string());
    }
    let mut decoded_len: Option<usize> = None;
    for engine in [
        base64::engine::general_purpose::STANDARD,
        base64::engine::general_purpose::STANDARD_NO_PAD,
        base64::engine::general_purpose::URL_SAFE,
    ] {
        if let Ok(bytes) = engine.decode(trimmed) {
            if bytes.len() == ED25519_PUBLIC_KEY_LEN {
                return Ok(trimmed.to_string());
            }
            decoded_len = Some(bytes.len());
        }
    }
    Err(match decoded_len {
        Some(n) => format!(
            "public_key is not a Telnyx account signing key: it decodes to {n} bytes and must \
             decode to {ED25519_PUBLIC_KEY_LEN}. Copy the ACCOUNT public key from Telnyx Mission \
             Control (base64, 32 bytes)."
        ),
        None => "public_key is not valid base64. Copy the ACCOUNT public key from Telnyx Mission \
                 Control (base64, 32 bytes)."
            .to_string(),
    })
}

/// Which Telnyx credential a request will use, and whose it is.
///
/// `tenant_owned` is answered by the SAME lookup that chose the key, so the meter ("does this
/// workspace pay the platform for this call?") and the billing ("which credential is the Telnyx
/// API call signed with?") can never disagree — kanban t_62712bc7.
struct TelnyxKey {
    api_key: String,
    /// true only when `api_key` came out of THIS workspace's own BYOK slot.
    tenant_owned: bool,
}

/// The workspace's own Telnyx key, or `None` when its slot holds nothing usable.
///
/// THE one rule behind every "is this workspace on its own Telnyx key?" question. A ROW is not a
/// key: the slot must be active AND its sealed value must OPEN to a non-empty string. An empty
/// slot (`api_key = ''` is exactly what this app stores for "no key") or a value that cannot be
/// authenticated falls through to the platform key — so it must also be METERED as platform usage.
/// Judging BYOK by a row count instead let a workspace skip the credit meter while its calls were
/// billed to the platform key (measured 2026-11-20: a workspace held `api_key = ''`,
/// `is_active = true`, and the row-count test called that BYOK).
async fn tenant_telnyx_key(db: &sqlx::PgPool, tenant_id: Uuid) -> Result<Option<String>, AppError> {
    let stored: Option<String> = sqlx::query_scalar(
        "SELECT api_key FROM provider_keys WHERE tenant_id = $1 AND provider = 'telnyx' \
         AND scope = 'tenant' AND is_active = true",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;

    let Some(stored) = stored else {
        return Ok(None);
    };
    // decrypt before use (CS-21); `open` never fails — an empty slot and an unauthenticated value
    // both come back empty, which is the same user-visible state as "no key stored".
    let key = crate::secret_box::open(tenant_id, &stored);
    if key.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(key))
}

/// Is this workspace on its OWN Telnyx key? (Metering, number purchase/release.)
async fn tenant_has_own_telnyx(db: &sqlx::PgPool, tenant_id: Uuid) -> Result<bool, AppError> {
    Ok(tenant_telnyx_key(db, tenant_id).await?.is_some())
}

/// The platform workspace: the account that holds the shared fleet Telnyx credential
/// (kanban t_5fe3ab07). Same lookup `legal_library` uses for the operator's own tenant.
pub async fn platform_workspace_id(db: &sqlx::PgPool) -> Result<Option<Uuid>, AppError> {
    let id: Option<Uuid> = crate::tenant_context::service(async {
        sqlx::query_scalar(
            "SELECT id FROM tenants \
              WHERE slug = 'swiftsoftware' OR lower(coalesce(name, '')) LIKE '%swiftsoftware%' \
              ORDER BY (slug = 'swiftsoftware') DESC, created_at ASC LIMIT 1",
        )
        .fetch_optional(db)
        .await
    })
    .await?;
    Ok(id)
}

/// The shared FLEET Telnyx key — the `provider_keys` row with `scope = 'platform'` (migration 315).
///
/// One Telnyx account (the fleet's) carries every workspace that has not brought its own key.
/// The value is sealed with the platform workspace's id (`secret_box`), so the row is read in the
/// declared Service scope: a workspace sending through the fleet account never sees the row, only
/// the send the platform paid for. An empty or unopenable value is the same state as "not
/// configured".
pub async fn platform_telnyx_key(db: &sqlx::PgPool) -> Result<Option<String>, AppError> {
    let row: Option<(Uuid, String)> = crate::tenant_context::service(async {
        sqlx::query_as(
            "SELECT tenant_id, api_key FROM provider_keys \
              WHERE provider = 'telnyx' AND scope = 'platform' AND is_active = true \
                AND api_key <> '' ORDER BY updated_at DESC LIMIT 1",
        )
        .fetch_optional(db)
        .await
    })
    .await?;
    Ok(row.and_then(|(owner, stored)| {
        let key = crate::secret_box::open(owner, &stored);
        (!key.trim().is_empty()).then_some(key)
    }))
}

/// The workspace's own `profile_id` (its Telnyx connection) from its provider_keys metadata.
async fn tenant_telnyx_profile(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
) -> Result<Option<String>, AppError> {
    let profile: Option<Option<String>> = sqlx::query_scalar(
        "SELECT NULLIF(metadata->>'profile_id', '') FROM provider_keys \
          WHERE tenant_id = $1 AND provider = 'telnyx' AND scope = 'tenant'",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await?;
    Ok(profile.flatten())
}

/// Get the Telnyx key for this workspace: BYOK first, then the shared FLEET account, then the
/// retired global row.
///
/// Returns WHICH key and WHOSE it is in one answer, because the callers that meter a request
/// (`webhook`, `send_sms`) must not be able to reach a different verdict than the one that signed
/// it — kanban t_62712bc7.
async fn resolve_telnyx_key(db: &sqlx::PgPool, tenant_id: Uuid) -> Result<TelnyxKey, AppError> {
    // Try BYOK first (the same content-aware rule the meter uses).
    if let Some(api_key) = tenant_telnyx_key(db, tenant_id).await? {
        return Ok(TelnyxKey {
            api_key,
            tenant_owned: true,
        });
    }

    // The shared FLEET Telnyx account (kanban t_5fe3ab07): every workspace without its own key
    // sends through the one account, so `tenant_owned = false` and the caller meters it as
    // platform usage.
    if let Some(api_key) = platform_telnyx_key(db).await? {
        return Ok(TelnyxKey {
            api_key,
            tenant_owned: false,
        });
    }

    // Legacy: a centrally-configured row (telnyx_config.api_key is retired empty by migration 283;
    // this arm only answers an older database).
    //
    // "No credential stored" is a USER-FIXABLE state, not a server fault. Answering 500 made every
    // Telnyx surface look broken for an account that has simply not added a key (proven live
    // 2026-09-22: GET /api/telnyx/available -> 500 "Internal server error" for a tenant with an
    // empty BYOK slot and no global config). A 422 that says where to fix it is the honest answer,
    // and it matches what google_calendar already answers when its own slot is empty.
    let global = get_global_config(db).await?.ok_or_else(|| {
        AppError::Validation(
            "Telnyx is not configured for this account: add your Telnyx API key under Provider Keys \
             in the Integration Center. Number search and sending both call api.telnyx.com, so a key \
             is required before either can work."
                .into(),
        )
    })?;

    if global.api_key.is_empty() {
        return Err(AppError::Validation(
            "Telnyx is not configured for this account: the platform-wide Telnyx key is empty. Add \
             your own key under Provider Keys in the Integration Center."
                .into(),
        ));
    }

    Ok(TelnyxKey {
        api_key: global.api_key,
        tenant_owned: false,
    })
}

/// Call the Telnyx REST API
async fn telnyx_api_request(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    api_base: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> Result<(reqwest::StatusCode, Value), AppError> {
    let api_key = resolve_telnyx_key(db, tenant_id).await?.api_key;
    let url = format!("{api_base}/v2{path}");
    let client = reqwest::Client::new();

    let mut req = client
        .request(method.clone(), &url)
        .header("Authorization", format!("Bearer {}", api_key))
        .header("Content-Type", "application/json");

    if let Some(b) = body {
        req = req.json(&b);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| AppError::Internal(format!("Telnyx API error: {}", e)))?;

    let status = resp.status();
    let resp_body: Value = resp
        .json()
        .await
        .map_err(|e| AppError::Internal(format!("Failed to parse Telnyx response: {}", e)))?;

    Ok((status, resp_body))
}

/// Spend one inbound-call credit, and answer whether there was one to spend.
///
/// The statement decrements ONLY a purse that holds at least one credit, and returns the balance
/// the spend left behind, so the charge and the answer can never disagree:
///
/// * `Some(remaining)` — one credit was spent; the call is paid for and may be answered.
/// * `None` — nothing was spent, because the purse was empty (or the workspace has no plan row).
///
/// Measured 2026-11-20 (kanban t_e2017eb0's follow-up): the previous statement decremented
/// unconditionally and RETURNED THE POST-DECREMENT BALANCE, which the caller tested with
/// `balance > 0`. A workspace holding exactly one credit was therefore answered with a hangup AND
/// had that credit burnt, so a single inbound call needed a balance of two and the last credit
/// could never be spent. Testing the pre-decrement balance (`> 0` in the WHERE clause) and refusing
/// no earlier than the empty purse is what makes one credit equal one answered call.
///
/// `tenant_plans` has no `is_active` column — its lifecycle column is `status`, and a tenant has at
/// most one row (`tenant_plans_tenant_id_key`). The purse is deliberately NOT gated on `status`: a
/// workspace that canceled or is past due still owns credits it already paid for, and hanging up on
/// its callers would charge the customer twice. An empty purse, an absent row, or a NULL balance are
/// the only refusals — and none of them costs the workspace anything.
async fn deduct_credit(
    conn: &mut sqlx::PgConnection,
    tenant_id: Uuid,
) -> Result<Option<i32>, AppError> {
    let remaining = sqlx::query_scalar::<_, i32>(
        "UPDATE tenant_plans
         SET credit_balance = COALESCE(credit_balance, 0) - 1,
             lifetime_credits = COALESCE(lifetime_credits, 0) + 1,
             updated_at = NOW()
         WHERE tenant_id = $1
           AND COALESCE(credit_balance, 0) > 0
         RETURNING credit_balance",
    )
    .bind(tenant_id)
    .fetch_optional(conn)
    .await?;

    Ok(remaining)
}

/// Resolve tenant_id from a called phone number (Telnyx inbound calls/SMS)
async fn tenant_id_for_number(db: &sqlx::PgPool, called_number: &str) -> Result<Uuid, AppError> {
    let normalized = if called_number.starts_with('+') {
        called_number.to_string()
    } else {
        format!("+{}", called_number)
    };

    let tenant_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT tenant_id FROM telnyx_numbers WHERE phone_number = $1 AND is_active = true LIMIT 1",
    )
    .bind(&normalized)
    .fetch_optional(db)
    .await?
    .flatten();

    tenant_id
        .ok_or_else(|| AppError::NotFound(format!("No tenant found for number: {}", normalized)))
}

// ---------------------------------------------------------------------------
// 1. POST /api/telnyx/send-sms — Send an outbound SMS
// ---------------------------------------------------------------------------
pub async fn send_sms(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<SendSmsRequest>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // Validate
    if req.to.is_empty() || req.body.is_empty() {
        return Err(AppError::Validation("to and body are required".into()));
    }

    // Normalize from number
    let from = if req.from.starts_with('+') {
        req.from.clone()
    } else {
        format!("+{}", req.from)
    };

    // Verify tenant owns the from number
    let owns_number = sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT id FROM telnyx_numbers WHERE tenant_id = $1 AND phone_number = $2 AND is_active = true"
    )
    .bind(tenant_id)
    .bind(&from)
    .fetch_optional(&state.db)
    .await?;

    if owns_number.is_none() {
        return Err(AppError::Validation(format!(
            "Number {} is not assigned to your account",
            from
        )));
    }

    // A NUMBER THAT CAN NEVER RECEIVE A TEXT IS NEVER HANDED TO TELNYX (2026-11-22). NANP reserves
    // exchange 555 with subscriber 0100–0199 for fiction: the send can only fail, and the failure is
    // charged to the same account that carries real customers' texts. Asked BEFORE the credential is
    // resolved, so the caller is told what actually happened instead of "Telnyx is not configured",
    // and the log records `suppressed` rather than a silent 200 that reads as sent.
    if let Some(reason) = crate::security::probe_addr::undeliverable_number(&req.to) {
        let message_id = Uuid::new_v4();
        let detail = format!("undeliverable_number:{reason}");
        sqlx::query(
            "INSERT INTO outbound_messages (id, tenant_id, channel, to_address, body, status, error_message)
             VALUES ($1, $2, 'sms', $3, $4, 'suppressed', $5)",
        )
        .bind(message_id)
        .bind(tenant_id)
        .bind(&req.to)
        .bind(&req.body)
        .bind(&detail)
        .execute(&state.db)
        .await?;
        tracing::info!(to = %req.to, reason = %reason, "text withheld: the number cannot receive one, so nothing was sent");
        return Ok((
            StatusCode::OK,
            Json(json!({
                "message_id": message_id,
                "status": "suppressed",
                "detail": detail,
                "from": from,
                "to": req.to,
            })),
        ));
    }

    // ── THE SMS CONSENT / DO-NOT-TEXT GATE (kanban t_d9573c38) ─────────────────────────────────
    // Before the credential is resolved and before Telnyx is asked: the local do-not-text list a
    // STOP text writes, then the shared consent layer's shadow answer for the phone (must_block
    // stops; a missing record is logged and let through; an unreachable service stops the send).
    // A refused text is recorded `suppressed` with the gate's sentence — never a silent 200 that
    // reads as sent, and never a provider call.
    let sms_purpose = match req
        .purpose
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("marketing")
    {
        "service" => "service",
        "marketing" => "marketing",
        other => {
            return Err(AppError::Validation(format!(
                "purpose must be 'service' or 'marketing' (got '{other}')"
            )));
        }
    };
    if let Some(reason) =
        crate::sms_compliance::gate(&state.db, tenant_id, &req.to, sms_purpose).await
    {
        let message_id = Uuid::new_v4();
        let detail = format!("consent_blocked:{reason}");
        sqlx::query(
            "INSERT INTO outbound_messages (id, tenant_id, channel, to_address, body, status, error_message)
             VALUES ($1, $2, 'sms', $3, $4, 'suppressed', $5)",
        )
        .bind(message_id)
        .bind(tenant_id)
        .bind(&req.to)
        .bind(&req.body)
        .bind(&detail)
        .execute(&state.db)
        .await?;
        tracing::info!(to = %req.to, "text withheld by the SMS consent gate: {reason}");
        return Ok((
            StatusCode::OK,
            Json(json!({
                "message_id": message_id,
                "status": "suppressed",
                "detail": detail,
                "from": from,
                "to": req.to,
            })),
        ));
    }

    // Resolve API key and send. ONE resolution answers both questions — which credential signs this
    // send, and whether this workspace pays the platform for it — so the messaging profile and the
    // key can never come from different sides (kanban t_62712bc7).
    let telnyx_key = resolve_telnyx_key(&state.db, tenant_id).await?;
    let api_key = telnyx_key.api_key;
    let messaging_profile_id = if telnyx_key.tenant_owned {
        None // BYOK — Telnyx manages the profile via the account key
    } else {
        // Use global config's messaging profile
        get_global_config(&state.db)
            .await?
            .and_then(|c| c.messaging_profile_id)
    };

    let mut payload = json!({
        "from": from,
        "to": req.to,
        "text": req.body,
    });

    if let Some(profile_id) = messaging_profile_id {
        payload["messaging_profile_id"] = json!(profile_id);
    }

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{}/v2/messages", state.config.telnyx_api_base))
        .header("Authorization", format!("Bearer {}", api_key))
        .json(&payload)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| AppError::Internal(format!("Telnyx send error: {}", e)))?;

    let status = resp.status();
    let resp_body: Value = resp
        .json()
        .await
        .map_err(|e| AppError::Internal(format!("Failed to parse Telnyx response: {}", e)))?;

    if !status.is_success() && status != 202 {
        let err_msg = resp_body
            .pointer("/errors/0/detail")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown Telnyx error");
        return Err(AppError::Internal(format!(
            "Telnyx SMS failed: {}",
            err_msg
        )));
    }

    // Extract message ID from Telnyx response
    let telnyx_msg_id = resp_body
        .pointer("/data/id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // Record the outbound SMS.  ONE row: this is the app's outbound log (channel='sms') and
    // `message_id` is its provider-message-id column, so the Telnyx id belongs here.
    //
    // The second INSERT into `outbound_sms` that used to sit below is GONE (card t_a8a3fa27): that
    // relation has never existed in coreswift_crm, so a successful send was logged to
    // outbound_messages and then the handler answered HTTP 500 — the SMS had already left, and the
    // caller had no way to learn that.  Nothing in this repository ever read `outbound_sms`; the
    // only fields it uniquely carried are `from_number` (the tenant's own number, in
    // `telnyx_numbers`) and the Telnyx message id (`message_id` here).
    let msg_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO outbound_messages (id, tenant_id, channel, to_address, subject, body, status, sent_at, message_id)
         VALUES ($1, $2, 'sms', $3, NULL, $4, 'sent', NOW(), $5)"
    )
    .bind(msg_id)
    .bind(tenant_id)
    .bind(&req.to)
    .bind(&req.body)
    .bind(&telnyx_msg_id)
    .execute(&state.db)
    .await?;

    Ok((
        StatusCode::OK,
        Json(json!({
            "message_id": msg_id,
            "telnyx_message_id": telnyx_msg_id,
            "status": "sent",
            "from": from,
            "to": req.to,
        })),
    ))
}

// ---------------------------------------------------------------------------
// 2. POST /api/telnyx/webhook — inbound call receiver (public; credential = Telnyx Ed25519 signature)
// ---------------------------------------------------------------------------
/// Telnyx voice/call event receiver.
///
/// The credential is the delivery's own Ed25519 signature (kanban t_fd5000e1): nothing here reads or
/// applies an event until [`verify::verify`] has authenticated the raw bytes against this
/// deployment's `TELNYX_PUBLIC_KEY`, judged the `telnyx-timestamp` freshness window, and confirmed
/// the delivery is not a replay of one already processed. The extractor is `Bytes` — never `Json` —
/// because the signature covers the exact bytes Telnyx sent and re-serialising a parsed `Value` would
/// change them. A delivery that fails verification is answered `401` (`503` when this deployment has
/// no key configured at all) and nothing from it is applied.
pub async fn webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let now = verify::now_unix();
    let tolerance = state.config.telnyx_signature_tolerance_secs;
    // ENV FIRST, then the operator row (`telnyx_config.public_key`), so an operator can bring
    // inbound verification up from the admin console with no file edit and no restart
    // (kanban t_e2017eb0). Both empty = the pre-existing 503 posture.
    let (signing_key, key_source) =
        resolve_signing_key(state.config.telnyx_public_key.as_deref(), &state.db).await?;
    tracing::debug!(
        "Telnyx voice webhook signing-key source: {}",
        key_source.as_str()
    );
    let delivery = match verify::verify(signing_key.as_deref(), &headers, &body, now, tolerance) {
        Ok(delivery) => delivery,
        Err(rejection) => {
            log_telnyx_refusal("voice", &rejection);
            return Ok(rejection.into_response());
        }
    };
    if verify::replay_guard().is_replayed(&delivery.signature, now, tolerance) {
        let rejection = verify::replayed_rejection();
        log_telnyx_refusal("voice", &rejection);
        return Ok(rejection.into_response());
    }

    let payload: Value = serde_json::from_slice(&body)
        .map_err(|e| AppError::BadRequest(format!("Invalid JSON body: {e}")))?;
    let response = process_voice_event(&state, &payload).await?;
    // Only now — with the effect landed, because any `?` above returned early — is the delivery
    // remembered, so a delivery whose first attempt failed on the database stays retryable.
    verify::replay_guard().ack(&delivery.signature, now, tolerance);
    Ok(Json(response).into_response())
}

/// The voice arm's own work.
async fn process_voice_event(state: &AppState, body: &Value) -> ApiResult<Value> {
    let event_type = body
        .pointer("/data/event_type")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();

    let call_control_id = body
        .pointer("/data/payload/call_control_id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let from_number = body
        .pointer("/data/payload/from")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let to_number = body
        .pointer("/data/payload/to")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    tracing::info!(
        "Telnyx voice webhook: event={}, from={:?}, to={:?}, call_ctrl={:?}",
        event_type,
        from_number,
        to_number,
        call_control_id
    );

    // Telnyx spells call-control events with DOTS (`call.initiated`, `call.answered`, `call.hangup`);
    // the arms below were written with UNDERSCORES. Measured 2026-11-20 on MissedCall Respondr (the
    // app this module was ported from, same code shape): a correctly-signed `call.initiated` delivery
    // answered `200 {"commands":[]}` and wrote NO `inbound_calls` row, so every real call was
    // acknowledged and then DROPPED — the whole inbound-call arm never ran. After that app's fix the
    // same signed event answered `{"commands":[{"type":"answer"}]}` and wrote the row.
    // Normalise the separator and match on the normalised key; the raw string stays in force for the
    // message arm (`message.received` already carries a dot) and for the log line above.
    let event_key = event_type.replace('.', "_");

    // Only process inbound calls
    if event_key != "call_received" && event_key != "call_initiated" {
        return Ok(json!({ "commands": [] }));
    }

    let called = to_number.clone().unwrap_or_default();
    let normalized_called = if called.starts_with('+') {
        called.clone()
    } else {
        format!("+{}", called)
    };

    let tenant_id = match tenant_id_for_number(&state.db, &normalized_called).await {
        Ok(id) => id,
        Err(_) => {
            tracing::warn!("Telnyx webhook: no tenant for number {}", normalized_called);
            return Ok(json!({"commands": [{"type": "hangup"}]}));
        }
    };

    // Check BYOK — a workspace on its own Telnyx key skips the platform purse entirely.
    //
    // This is the SAME lookup `resolve_telnyx_key` uses to decide which credential an outbound
    // call carries (kanban t_62712bc7). It used to be a row COUNT, so a workspace holding an empty
    // BYOK slot was exempted from the meter while its calls were billed to the PLATFORM key; the
    // slot now has to hold a sealed value that opens to a non-empty key, or the call is metered.
    let byok = tenant_has_own_telnyx(&state.db, tenant_id).await?;

    // The spend and the two rows it pays for are ONE unit of work. Telnyx retries a non-2xx
    // delivery, so a credit committed before a failed INSERT would be charged a second time when the
    // retry lands — one answered call must cost exactly one credit and write exactly two rows.
    let mut tx = state.db.begin().await?;

    if !byok {
        match deduct_credit(&mut tx, tenant_id).await? {
            Some(remaining) => tracing::info!(
                "Tenant {} spent 1 inbound-call credit, {} left",
                tenant_id,
                remaining
            ),
            None => {
                tracing::warn!(
                    "Tenant {} has no inbound-call credit left — hanging up, nothing spent",
                    tenant_id
                );
                return Ok(json!({ "commands": [{ "type": "hangup" }] }));
            }
        }
    }

    let caller = from_number.unwrap_or_else(|| "unknown".to_string());
    let normalized_caller = if caller.starts_with('+') {
        caller
    } else {
        format!("+{}", caller)
    };

    // Record inbound call
    let call_id = Uuid::new_v4();
    let now = chrono::Utc::now();

    sqlx::query(
        "INSERT INTO inbound_calls (id, tenant_id, caller_number, called_number, call_time, disposition)
         VALUES ($1, $2, $3, $4, $5, 'missed')"
    )
    .bind(call_id)
    .bind(tenant_id)
    .bind(&normalized_caller)
    .bind(&normalized_called)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    // Record call log
    sqlx::query(
        "INSERT INTO call_logs (id, tenant_id, caller_number, called_number, duration, disposition, cost, recorded)
         VALUES ($1, $2, $3, $4, NULL, 'missed', $5, false)"
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(&normalized_caller)
    .bind(&normalized_called)
    .bind(if byok { None } else { Some(1.0_f64) })
    .execute(&mut *tx)
    .await?;

    // Both rows landed, so the call is paid for: only now does the credit leave the purse.
    tx.commit().await?;

    // A CALLER IS READY NOW (lead-scoring spec: booking, quote request or call in = HOT for 72
    // hours whatever the score). The caller's number is matched to a contact in THIS tenant;
    // no match is a caller we do not know, not an error. Fire-and-forget: Telnyx still gets its
    // answer on time.
    {
        let digits: String = normalized_caller
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect();
        let last10: String = digits
            .chars()
            .rev()
            .take(10)
            .collect::<Vec<char>>()
            .into_iter()
            .rev()
            .collect();
        if last10.len() >= 7 {
            let db = state.db.clone();
            crate::tenant_context::spawn_scoped(async move {
                let found: Option<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM contacts WHERE tenant_id=$1 AND phone IS NOT NULL \
                        AND RIGHT(regexp_replace(phone,'\\D','','g'), 10) = $2 LIMIT 1",
                )
                .bind(tenant_id)
                .bind(&last10)
                .fetch_optional(&db)
                .await
                .ok()
                .flatten();
                if let Some(cid) = found {
                    let dedupe = format!("call:{}:{}", cid, call_id);
                    if let Err(e) = crate::scoring::engine::calculate_score_event(
                        &db,
                        tenant_id,
                        cid,
                        crate::scoring::engine::ScoreEvent {
                            event_type: "call_logged",
                            reason: None,
                            dedupe: Some(dedupe),
                        },
                    )
                    .await
                    {
                        tracing::warn!(error = %e, "an inbound call could not update the contact's score");
                    }
                }
            });
        }
    }

    tracing::info!(
        "Processed Telnyx inbound call for tenant {}: call_id={}",
        tenant_id,
        call_id
    );

    // Return answer + gather commands (same as MissedCall Respondr)
    Ok(json!({
        "commands": [
            {"type": "answer"},
            {
                "type": "record_start",
                "options": {"format": "wav", "play_beep": false}
            },
            {
                "type": "gather_using_audio",
                "options": {
                    "invalid_audio_url": "default",
                    "inter_digit_timeout_ms": 2000,
                    "max_digits": 1,
                    "timeout_millis": 10000
                }
            }
        ]
    }))
}

// ---------------------------------------------------------------------------
// 3. POST /api/telnyx/sms-webhook — inbound SMS receiver (public; credential = Telnyx Ed25519 signature)
// ---------------------------------------------------------------------------
/// Telnyx inbound-SMS event receiver. Same credential and same order as the voice arm above: verify
/// the Ed25519 signature over `telnyx-timestamp|body`, judge freshness, refuse a replay, and only
/// then parse and apply the event. This is the receiver whose tenant lookup made the gap matter: the
/// `to` number picks the workspace the event is written into.
pub async fn sms_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let now = verify::now_unix();
    let tolerance = state.config.telnyx_signature_tolerance_secs;
    // Same key resolution as the voice arm: ENV FIRST, then the operator row (kanban t_e2017eb0).
    let (signing_key, key_source) =
        resolve_signing_key(state.config.telnyx_public_key.as_deref(), &state.db).await?;
    tracing::debug!(
        "Telnyx sms webhook signing-key source: {}",
        key_source.as_str()
    );
    let delivery = match verify::verify(signing_key.as_deref(), &headers, &body, now, tolerance) {
        Ok(delivery) => delivery,
        Err(rejection) => {
            log_telnyx_refusal("sms", &rejection);
            return Ok(rejection.into_response());
        }
    };
    if verify::replay_guard().is_replayed(&delivery.signature, now, tolerance) {
        let rejection = verify::replayed_rejection();
        log_telnyx_refusal("sms", &rejection);
        return Ok(rejection.into_response());
    }

    let payload: Value = serde_json::from_slice(&body)
        .map_err(|e| AppError::BadRequest(format!("Invalid JSON body: {e}")))?;
    let response = process_inbound_sms(&state, &payload).await?;
    verify::replay_guard().ack(&delivery.signature, now, tolerance);
    Ok(Json(response).into_response())
}

/// The SMS arm's own work.
async fn process_inbound_sms(state: &AppState, body: &Value) -> ApiResult<Value> {
    let event_type = body
        .pointer("/data/event_type")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();

    tracing::info!("Telnyx SMS webhook received: event_type={}", event_type);

    // The SMS arm answers three shapes of event: an inbound text (routed to the workspace that
    // owns the number it arrived on) and the two delivery receipts for a text we sent
    // (kanban t_5fe3ab07). Anything else is acked so Telnyx stops redelivering it.
    match event_type.as_str() {
        "message.received" => return record_inbound_sms(state, body).await,
        "message.sent" | "message.finalized" | "message.delivery_update" => {
            return apply_sms_receipt(state, &event_type, body).await;
        }
        _ => return Ok(json!({"status": "ack"})),
    }
}

/// A Telnyx party as a phone number: the messaging API sends `{ "phone_number": "…" }` objects
/// (and an array for `to`), while older call events send a bare string. Read every shape so a real
/// delivery is never dropped as "no number" — the previous `as_str()` read returned None for
/// EVERY real `message.received`, so inbound SMS could never be routed (kanban t_5fe3ab07).
fn party_number(pointer: &Value) -> Option<String> {
    pointer
        .as_str()
        .map(str::to_string)
        .or_else(|| {
            pointer
                .pointer("/phone_number")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .or_else(|| {
            pointer
                .as_array()
                .and_then(|a| a.first())
                .and_then(party_number)
        })
}

/// The inbound-SMS arm: a person texting a number this workspace owns (kanban t_5fe3ab07).
async fn record_inbound_sms(state: &AppState, body: &Value) -> ApiResult<Value> {
    let from_number = body.pointer("/data/payload/from").and_then(party_number);

    let to_number = body.pointer("/data/payload/to").and_then(party_number);

    let text = body
        .pointer("/data/payload/text")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();

    let telnyx_msg_id = body
        .pointer("/data/payload/id")
        .and_then(|v| v.as_str())
        .or_else(|| body.pointer("/data/id").and_then(|v| v.as_str()))
        .map(|s| s.to_string());

    tracing::info!(
        "Inbound SMS: from={:?}, to={:?}, body={}",
        from_number,
        to_number,
        text
    );

    let called = to_number.clone().unwrap_or_default();
    let normalized_called = if called.starts_with('+') {
        called
    } else {
        format!("+{}", called)
    };

    // Resolve tenant from the "to" number (the number the SMS was sent to)
    match tenant_id_for_number(&state.db, &normalized_called).await {
        Ok(tenant_id) => {
            let normalized_from = from_number
                .as_ref()
                .map(|s| {
                    if s.starts_with('+') {
                        s.clone()
                    } else {
                        format!("+{}", s)
                    }
                })
                .unwrap_or_else(|| "unknown".to_string());

            // Record inbound SMS as an event.
            // `events.title` is NOT NULL and this INSERT omitted it: the statement died on 23502 and the
            // `?` below turned every inbound SMS into a 500 for Telnyx, so `sms.received` was never
            // recorded (measured live 2026-09-25, t_2cc3384f). Same "<event_type> from <source>"
            // derivation as src/events/handlers.rs.
            sqlx::query(
                "INSERT INTO events (id, tenant_id, source, event_type, entity_type, payload, title)
                 VALUES ($1, $2, 'telnyx', 'sms.received', 'message', $3, $4)",
            )
            .bind(Uuid::new_v4())
            .bind(tenant_id)
            .bind(json!({
                "from": normalized_from,
                "to": normalized_called,
                "text": text,
                "telnyx_message_id": telnyx_msg_id,
                "direction": "inbound",
            }))
            .bind("sms.received from telnyx")
            .execute(&state.db)
            .await?;

            // ── STOP / STOPALL / UNSUBSCRIBE / START / HELP (kanban t_d9573c38) ────────────────
            // A carrier keyword is applied BEFORE anything else reads the text: the local
            // do-not-text row is written (or lifted on START) and the same event is reported to
            // the shared consent service. A failed report is logged inside and never turns the
            // person's opt-out into a 500 for Telnyx (the local list already stopped their texts).
            let received_at = body
                .pointer("/data/payload/received_at")
                .or_else(|| body.pointer("/data/occurred_at"))
                .and_then(|v| v.as_str())
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|t| t.with_timezone(&chrono::Utc))
                .unwrap_or_else(chrono::Utc::now);
            if let Some(action) = crate::sms_compliance::handle_inbound_keyword(
                &state.db,
                tenant_id,
                &normalized_from,
                &text,
                telnyx_msg_id.as_deref().unwrap_or(""),
                received_at,
            )
            .await
            {
                tracing::info!(
                    tenant = %tenant_id,
                    keyword = action.keyword,
                    local = action.local,
                    service = %action.service,
                    "inbound SMS keyword handled"
                );
            }

            tracing::info!(
                "Inbound SMS recorded for tenant {}: from={}",
                tenant_id,
                normalized_from
            );
        }
        Err(e) => {
            tracing::warn!(
                "No tenant found for SMS destination {}: {}",
                normalized_called,
                e
            );
        }
    }

    Ok(json!({"status": "received"}))
}

/// Map Telnyx's own status word for one recipient to this app's `outbound_messages.status`.
/// `None` = a word that says nothing about delivery (queued / accepted), so nothing changes.
fn map_delivery_word(word: &str) -> Option<&'static str> {
    match word.trim().to_ascii_lowercase().as_str() {
        "delivered" => Some("delivered"),
        "sent" | "sending" => Some("sent"),
        "delivery_failed"
        | "delivery_unconfirmed"
        | "failed"
        | "rejected"
        | "expired"
        | "undelivered" => Some("failed"),
        _ => None,
    }
}

/// Apply one outbound MESSAGE event (`message.sent`, `message.finalized`, `message.delivery_update`)
/// to the `outbound_messages` row the send path wrote, keyed by Telnyx's own message id
/// (kanban t_5fe3ab07).
///
/// The provider's own words decide the outcome; `delivered` is TERMINAL (no later event may
/// un-confirm a delivery); a failure carries Telnyx's own sentence into `error_message`. An event
/// whose id matches no open row changes nothing and is acked, so Telnyx stops redelivering it.
async fn apply_sms_receipt(state: &AppState, event_type: &str, body: &Value) -> ApiResult<Value> {
    let provider_id = body
        .pointer("/data/payload/id")
        .and_then(|v| v.as_str())
        .or_else(|| body.pointer("/data/id").and_then(|v| v.as_str()))
        .unwrap_or_default()
        .to_string();
    if provider_id.is_empty() {
        return Ok(json!({"status": "ack", "matched": false}));
    }

    let word = body
        .pointer("/data/payload/to/0/status")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let errors: Vec<String> = body
        .pointer("/data/payload/errors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    e.pointer("/detail")
                        .or_else(|| e.pointer("/title"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();

    // A failure is reported two ways — a failure word or a non-empty `errors` array. Either is the
    // provider's verdict, and the error text is Telnyx's own sentence.
    let mapped = if errors.is_empty() {
        map_delivery_word(word).or_else(|| {
            // `message.finalized` with no recipient word and no error is Telnyx saying the carrier
            // is done with the message: delivered.
            (event_type == "message.finalized").then_some("delivered")
        })
    } else {
        Some("failed")
    };

    let Some(status) = mapped else {
        return Ok(json!({"status": "ack", "matched": false}));
    };

    let detail = if status == "failed" {
        if errors.is_empty() {
            Some(format!(
                "Telnyx reported {} for this message",
                if word.is_empty() { event_type } else { word }
            ))
        } else {
            Some(errors.join("; "))
        }
    } else {
        None
    };

    // `delivered` is terminal; a sent/delivered receipt fills `sent_at` if the send path left it
    // NULL. The UPDATE is keyed on the provider message id and returns the row's tenant so the
    // activity record lands in the workspace that sent it.
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE outbound_messages \
            SET status = $1, \
                error_message = COALESCE($2, error_message), \
                sent_at = CASE WHEN $1 IN ('sent', 'delivered') THEN COALESCE(sent_at, NOW()) ELSE sent_at END \
          WHERE message_id = $3 AND channel = 'sms' AND status <> 'delivered' \
      RETURNING id, tenant_id",
    )
    .bind(status)
    .bind(detail.as_deref())
    .bind(&provider_id)
    .fetch_optional(&state.db)
    .await?;

    let Some((message_row_id, tenant_id)) = row else {
        tracing::info!(
            event = %event_type,
            provider_message_id = %provider_id,
            "Telnyx SMS receipt matched no open outbound row (already delivered or unknown id)"
        );
        return Ok(json!({"status": "ack", "matched": false}));
    };

    let event_name = if status == "delivered" {
        "sms.delivered"
    } else if status == "failed" {
        "sms.failed"
    } else {
        "sms.sent"
    };
    sqlx::query(
        "INSERT INTO events (id, tenant_id, source, event_type, entity_type, entity_id, payload, title) \
         VALUES ($1, $2, 'telnyx', $3, 'message', $4, $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(event_name)
    .bind(message_row_id)
    .bind(json!({
        "outbound_message_id": message_row_id,
        "telnyx_message_id": provider_id,
        "status": status,
        "provider_status": word,
        "detail": detail,
    }))
    .bind(format!("{event_name} from telnyx"))
    .execute(&state.db)
    .await?;

    tracing::info!(
        %tenant_id,
        event = %event_type,
        provider_message_id = %provider_id,
        status,
        "Telnyx SMS receipt applied"
    );

    Ok(json!({"status": "received", "event": event_type, "applied": status, "matched": true}))
}

// ---------------------------------------------------------------------------
// 4. GET /api/telnyx/numbers — List purchased numbers for current tenant
// ---------------------------------------------------------------------------
pub async fn list_numbers(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let numbers = sqlx::query_as::<_, TelnyxNumber>(
        // Only ATTACHED numbers: a detached (or released) row is history, not a number this
        // workspace can send from or receive on (kanban t_5fe3ab07).
        "SELECT id, tenant_id, phone_number, friendly_name, provider, capabilities, is_active, telnyx_connection_id, created_at, updated_at
         FROM telnyx_numbers
         WHERE tenant_id = $1 AND is_active = true
         ORDER BY phone_number ASC"
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await?;

    Ok(Json(json!({ "count": numbers.len(), "items": numbers })))
}

// ---------------------------------------------------------------------------
// 5. POST /api/telnyx/numbers — Purchase/assign a number
// ---------------------------------------------------------------------------
pub async fn purchase_number(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<PurchaseNumberRequest>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let number = if req.number.starts_with('+') {
        req.number.clone()
    } else {
        format!("+{}", req.number)
    };

    // Check if already assigned and active
    let existing_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM telnyx_numbers WHERE phone_number = $1 AND is_active = true",
    )
    .bind(&number)
    .fetch_optional(&state.db)
    .await?
    .flatten();

    if let Some(existing_id) = existing_id {
        let current_tenant: Option<Uuid> =
            sqlx::query_scalar("SELECT tenant_id FROM telnyx_numbers WHERE id = $1")
                .bind(existing_id)
                .fetch_one(&state.db)
                .await?;

        if current_tenant == Some(tenant_id) {
            return Err(AppError::Duplicate(
                "Number already assigned to your account".into(),
            ));
        }

        // A number already assigned to another workspace is NOT the caller's to take (kanban
        // t_5fe3ab07): the old reassign arm let any workspace claim a number another workspace was
        // using and silently moved that workspace's inbound texts. On the shared fleet account the
        // operator moves numbers between workspaces (POST /api/admin/telnyx-numbers).
        tracing::warn!(
            %tenant_id, %existing_id, %number,
            "refused: number already assigned to another account"
        );
        return Err(AppError::Validation(format!(
            "{} is already assigned to another workspace. Ask support to move it, or add your own \
             Telnyx API key under Provider Keys to buy a number of your own.",
            number
        )));
    }

    // A workspace on the shared FLEET account cannot buy a number by itself (kanban t_5fe3ab07):
    // the purchase would be charged to the platform's Telnyx account with nothing collected from
    // the workspace. The operator attaches fleet numbers to a workspace
    // (`POST /api/admin/telnyx-numbers`); a workspace that wants to buy its own brings its own
    // Telnyx key (BYOK) and buys it on its own account. The key resolution answers both questions
    // at once, so the account that pays is the account that signs.
    let key = resolve_telnyx_key(&state.db, tenant_id).await?;
    if !key.tenant_owned {
        return Err(AppError::Validation(
            "Numbers on the shared fleet SMS account are added by the operator. Ask support to \
             attach a number to this workspace, or add your own Telnyx API key under Provider \
             Keys to buy a number on your own account."
                .into(),
        ));
    }

    let client = reqwest::Client::new();
    let mut purchase_payload = json!({
        "phone_number": number,
    });
    if let Some(conn_id) = tenant_telnyx_profile(&state.db, tenant_id).await? {
        purchase_payload["connection_id"] = json!(conn_id);
    }

    let resp = client
        .post(format!("{}/v2/phone_numbers", state.config.telnyx_api_base))
        .header("Authorization", format!("Bearer {}", key.api_key))
        .json(&purchase_payload)
        .send()
        .await
        .map_err(|e| AppError::Internal(format!("Telnyx purchase error: {}", e)))?;

    let resp_status = resp.status();
    let resp_body: Value = resp.json().await.map_err(|e| {
        AppError::Internal(format!("Failed to parse Telnyx purchase response: {}", e))
    })?;

    if !resp_status.is_success() {
        return Err(AppError::Internal(format!(
            "Telnyx purchase failed ({}): {}",
            resp_status, resp_body
        )));
    }

    // Insert locally
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO telnyx_numbers (id, tenant_id, phone_number, friendly_name, provider, is_active)
         VALUES ($1, $2, $3, $4, 'telnyx', true)"
    )
    .bind(id)
    .bind(tenant_id)
    .bind(&number)
    .bind(&req.friendly_name)
    .execute(&state.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "number": number,
            "assigned": true,
            "reassigned": false
        })),
    ))
}

// ---------------------------------------------------------------------------
// 6. DELETE /api/telnyx/numbers/:id — Release/unassign a number
// ---------------------------------------------------------------------------
pub async fn delete_number(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let number = sqlx::query_as::<_, TelnyxNumber>(
        "SELECT * FROM telnyx_numbers WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Number not found or not owned by account".into()))?;

    // A number on the shared FLEET account belongs to the platform: releasing it here only
    // detaches it from this workspace and NEVER deletes it at Telnyx, which would take it away
    // from every other workspace on the account (kanban t_5fe3ab07). A BYOK workspace owns its
    // number at Telnyx and its release is real; a Telnyx refusal never blocks the local detach.
    let byok = tenant_has_own_telnyx(&state.db, tenant_id).await?;
    if byok {
        let _ = telnyx_api_request(
            &state.db,
            tenant_id,
            &state.config.telnyx_api_base,
            reqwest::Method::DELETE,
            &format!(
                "/phone_numbers/{}",
                number.phone_number.trim_start_matches('+')
            ),
            None,
        )
        .await;
    }

    // Detach: the row is removed rather than soft-deleted. `telnyx_numbers` is UNIQUE
    // (phone_number, is_active), so a second inactive row for the same number 500s on that index,
    // and a released number is no longer one this workspace owns (kanban t_5fe3ab07).
    sqlx::query("DELETE FROM telnyx_numbers WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;

    Ok(Json(json!({
        "deleted": true,
        "id": id,
        "number": number.phone_number
    })))
}

// ---------------------------------------------------------------------------
// 7. GET /api/telnyx/available — Search available numbers from Telnyx
// ---------------------------------------------------------------------------
pub async fn search_available_numbers(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(query): Query<AvailableNumbersQuery>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let filter = query.filter.unwrap_or_else(|| "555".to_string());
    let limit = query.limit.unwrap_or(10).min(50);

    let (status, body) = telnyx_api_request(
        &state.db,
        tenant_id,
        &state.config.telnyx_api_base,
        reqwest::Method::GET,
        &format!(
            "/available_phone_numbers?filter[number][starts_with]={}&page[size]={}",
            filter, limit
        ),
        None,
    )
    .await?;

    if !status.is_success() {
        tracing::warn!(
            "Telnyx available numbers search failed: {} {:?}",
            status,
            body
        );
    }

    let numbers = body
        .pointer("/data")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter().map(|item| {
                json!({
                    "phone_number": item.pointer("/attributes/phone_number").and_then(|v| v.as_str()),
                    "region": item.pointer("/attributes/region_information").and_then(|r| r.as_array()).and_then(|ri| ri.first()).and_then(|r| r.pointer("/region_name")).and_then(|v| v.as_str()),
                    "rate_center": item.pointer("/attributes/rate_center").and_then(|v| v.as_str()),
                    "cost": item.pointer("/attributes/cost_information/monthly_cost").and_then(|v| v.as_str()),
                    "features": item.pointer("/attributes/features").and_then(|v| v.as_array()),
                })
            }).collect::<Vec<_>>()
        })
        .unwrap_or_default();

    Ok(Json(json!({
        "count": numbers.len(),
        "items": numbers,
    })))
}

// ---------------------------------------------------------------------------
// 8. GET /api/telnyx/config — Get Telnyx API config
// ---------------------------------------------------------------------------
pub async fn get_config(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // Check BYOK first. `api_key <> ''` matters: an empty slot (is_active=true, no secret) is not
    // a configuration, and treating it as one made this endpoint answer `mode: "byok"` with
    // `api_key_set: false` while every real call fell through to a 500.
    let byok_key: Option<String> = sqlx::query_scalar(
        "SELECT api_key FROM provider_keys WHERE tenant_id = $1 AND provider = 'telnyx' \
         AND scope = 'tenant' AND is_active = true AND api_key <> ''",
    )
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?;

    if let Some(ref key) = byok_key {
        let key = crate::secret_box::open(tenant_id, key);
        if key.is_empty() {
            // an empty OR unreadable slot is not a configuration; fall through to the central mode
            return Ok(Json(json!({
                "mode": "none",
                "api_key_set": false,
                "message": "No Telnyx API key stored for this account.",
            })));
        }
        return Ok(Json(json!({
            "mode": "byok",
            "api_key_masked": mask_key(&key),
            "api_key_set": !key.is_empty(),
        })));
    }

    // The shared FLEET account (kanban t_5fe3ab07): the deployment's own sealed Telnyx credential.
    // Reported as its own mode so a workspace can tell "my key" from "the fleet account" — and so
    // the screen can say where the sending number and account come from.
    if let Some(key) = platform_telnyx_key(&state.db).await? {
        let global = get_global_config(&state.db).await?;
        return Ok(Json(json!({
            "mode": "platform",
            "api_key_set": true,
            "api_key_masked": mask_key(&key),
            "messaging_profile_id": global.as_ref().and_then(|c| c.messaging_profile_id.clone()),
            "profile_id": global.as_ref().and_then(|c| c.profile_id.clone()),
            "note": "Sending through the shared fleet Telnyx account. Add your own Telnyx API key to send from your own account.",
        })));
    }

    // Global config
    let global = get_global_config(&state.db).await?;
    match global {
        Some(c) => Ok(Json(json!({
            "mode": "global",
            "api_key_set": !c.api_key.is_empty(),
            "api_key_masked": if c.api_key.is_empty() { None } else { Some(mask_key(&c.api_key)) },
            "messaging_profile_id": c.messaging_profile_id,
            "profile_id": c.profile_id,
        }))),
        None => Ok(Json(json!({
            "mode": "none",
            "api_key_set": false,
        }))),
    }
}

// ---------------------------------------------------------------------------
// 9. PUT /api/telnyx/config — Update Telnyx API config
// ---------------------------------------------------------------------------
pub async fn update_config(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<TelnyxConfigUpdate>,
) -> ApiResult<impl IntoResponse> {
    let tenant_id = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // The shared FLEET credential is written from the admin console (scope='platform'), never from
    // a workspace's own config form: for the platform workspace the two rows would collide on
    // (tenant_id, provider) and a workspace save would silently replace the fleet key (kanban
    // t_5fe3ab07).
    if let Some(existing_scope) = sqlx::query_scalar::<_, String>(
        "SELECT scope FROM provider_keys WHERE tenant_id = $1 AND provider = 'telnyx'",
    )
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?
    {
        if existing_scope == "platform" {
            return Err(AppError::Validation(
                "The fleet Telnyx key for this workspace is managed in the admin console \
                 (Platform -> Telnyx). A workspace key cannot replace it."
                    .into(),
            ));
        }
    }

    // CS-21 (t_9da15119): this is the SECOND write path into `provider_keys.api_key`. It used to
    // bind the raw request value, so a Telnyx key saved here was stored in PLAINTEXT even after the
    // upsert path had been sealed — a live credential one `select` away. Every writer goes through
    // `secret_box::seal`; a client that round-trips the MASK it was shown must not overwrite the
    // real secret with the mask.
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT api_key FROM provider_keys WHERE tenant_id = $1 AND provider = 'telnyx'",
    )
    .bind(tenant_id)
    .fetch_optional(&state.db)
    .await?;
    let submitted_is_mask = existing
        .as_deref()
        .map(|cur| {
            let cur_plain = crate::secret_box::open(tenant_id, cur);
            !cur_plain.is_empty() && mask_key(&cur_plain) == req.api_key
        })
        .unwrap_or(false);
    let (stored_secret, plain_for_mask) = if submitted_is_mask {
        let cur = existing.clone().unwrap_or_default();
        let plain = crate::secret_box::open(tenant_id, &cur);
        (cur, plain)
    } else {
        (
            crate::secret_box::seal(tenant_id, &req.api_key)?,
            req.api_key.clone(),
        )
    };

    // Upsert into provider_keys for this tenant (BYOK mode)
    sqlx::query(
        "INSERT INTO provider_keys (tenant_id, provider, api_key, metadata, is_active, scope)
         VALUES ($1, 'telnyx', $2, $3, true, 'tenant')
         ON CONFLICT (tenant_id, provider)
         DO UPDATE SET api_key = EXCLUDED.api_key,
                       metadata = CASE WHEN EXCLUDED.metadata = '{}'::jsonb THEN provider_keys.metadata ELSE EXCLUDED.metadata END,
                       is_active = true,
                       updated_at = NOW()"
    )
    .bind(tenant_id)
    .bind(&stored_secret)
    .bind(json!({
        "profile_id": req.profile_id,
        "messaging_profile_id": req.messaging_profile_id,
    }))
    .execute(&state.db)
    .await?;

    tracing::info!("Telnyx config updated for tenant {} (BYOK)", tenant_id);

    Ok(Json(json!({
        "message": "Telnyx configuration saved",
        "mode": "byok",
        "api_key_masked": mask_key(&plain_for_mask),
    })))
}
