//! Provider Keys handlers — CRUD for provider_key records, read-only for available_providers.
use crate::auth::models::Claims;
use crate::errors::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

pub(crate) fn mask_key(key: &str) -> String {
    if key.len() <= 6 {
        return "***".to_string();
    }
    let prefix = &key[..3];
    let suffix = &key[key.len() - 3..];
    format!("{}...{}", prefix, suffix)
}

/// The companion credentials of a slot, opened per value and masked. NEVER the sealed map, never clear.
pub(crate) fn masked_secrets(tenant_id: Uuid, stored: &Value) -> Value {
    let mut out = serde_json::Map::new();
    if let Value::Object(map) = stored {
        for (field, sealed) in map {
            if let Some(sealed) = sealed.as_str() {
                let plain = crate::secret_box::open(tenant_id, sealed);
                if !plain.trim().is_empty() {
                    out.insert(field.clone(), json!(mask_key(&plain)));
                }
            }
        }
    }
    Value::Object(out)
}

/// Merge newly submitted companion credentials into the stored sealed map (kanban t_4241f51d).
///
/// Rules, all of them load-bearing for a real console:
///  * an EMPTY value is ignored — opening the "replace key" dialog and leaving the webhook secret blank
///    must not erase the secret that is already working;
///  * a value that equals the MASK of what is stored keeps the stored secret (the client round-trips
///    what it was shown);
///  * everything else is sealed for this tenant before it is written.
fn merge_secrets(
    tenant_id: Uuid,
    existing: Option<&Value>,
    submitted: Option<&Value>,
) -> Result<Value, AppError> {
    let mut out = serde_json::Map::new();
    let empty = Value::Object(serde_json::Map::new());
    let current = existing.unwrap_or(&empty);
    if let Value::Object(map) = current {
        for (field, sealed) in map {
            if let Some(sealed) = sealed.as_str() {
                out.insert(field.clone(), json!(sealed));
            }
        }
    }
    if let Some(Value::Object(map)) = submitted {
        for (field, value) in map {
            let Some(plain) = value.as_str().map(str::trim).filter(|v| !v.is_empty()) else {
                continue;
            };
            let already_masked = current
                .get(field)
                .and_then(|v| v.as_str())
                .map(|sealed| {
                    let opened = crate::secret_box::open(tenant_id, sealed);
                    !opened.trim().is_empty() && mask_key(&opened) == plain
                })
                .unwrap_or(false);
            if already_masked {
                continue;
            }
            out.insert(
                field.clone(),
                json!(crate::secret_box::seal(tenant_id, plain)?),
            );
        }
    }
    Ok(Value::Object(out))
}

pub async fn list_available_providers(State(s): State<AppState>) -> ApiResult<impl IntoResponse> {
    let rows = sqlx::query(
        // category + signup_url (migration 302, fleet rule 2026-12-15): the Integration Center is a
        // catalogue GRID — each card carries its category badge and, where the provider has a public
        // sign-up, a "Sign up at …" link. Both come from the catalogue row so a connector added
        // later needs no code change.
        "SELECT key, name, description, requires_base_url, requires_metadata, requires_secrets, icon, COALESCE(coming_soon, false) AS coming_soon, COALESCE(category, 'Other') AS category, signup_url FROM available_providers ORDER BY name"
    ).fetch_all(&s.db).await?;
    let providers: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "key": row.get::<String,_>("key"),
                "name": row.get::<String,_>("name"),
                "description": row.get::<Option<String>,_>("description"),
                "requires_base_url": row.get::<bool,_>("requires_base_url"),
                "requires_metadata": row.get::<Value,_>("requires_metadata"),
                // Companion credentials sealed one-per-value (kanban t_4241f51d): the console renders a
                // password input per field and never receives a stored value back in clear.
                "requires_secrets": row.get::<Value,_>("requires_secrets"),
                "icon": row.get::<Option<String>,_>("icon"),
                // Authoritative Coming Soon flag (migration 119). The consoles render a row
                // with `coming_soon: true` as a non-interactive card, so this field replaces
                // their temporary hardcoded bridge list.
                "coming_soon": row.get::<bool,_>("coming_soon"),
                "category": row.get::<String,_>("category"),
                "signup_url": row.get::<Option<String>,_>("signup_url"),
            })
        })
        .collect();
    Ok(Json(
        json!({ "count": providers.len(), "items": providers }),
    ))
}

pub async fn list_provider_keys(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let rows = sqlx::query(
        "SELECT pk.id, pk.tenant_id, pk.provider, pk.api_key, pk.secrets, pk.base_url, pk.metadata, pk.is_active, pk.scope, pk.created_at, pk.updated_at, ap.name AS provider_name, ap.icon AS provider_icon FROM provider_keys pk LEFT JOIN available_providers ap ON ap.key = pk.provider WHERE pk.tenant_id = $1 ORDER BY pk.provider"
    ).bind(tenant_id).fetch_all(&s.db).await?;
    let keys: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "id": row.get::<Uuid,_>("id"),
                "tenant_id": row.get::<Uuid,_>("tenant_id"),
                "provider": row.get::<String,_>("provider"),
                "api_key_masked": mask_key(&crate::secret_box::open(row.get::<Uuid,_>("tenant_id"), &row.get::<String,_>("api_key"))),
                "secrets_masked": masked_secrets(row.get::<Uuid,_>("tenant_id"), &row.get::<Value,_>("secrets")),
                "base_url": row.get::<Option<String>,_>("base_url"),
                "metadata": row.get::<Value,_>("metadata"),
                "is_active": row.get::<bool,_>("is_active"),
                "scope": row.get::<String,_>("scope"),
                "provider_name": row.get::<Option<String>,_>("provider_name"),
                "provider_icon": row.get::<Option<String>,_>("provider_icon"),
                "created_at": row.get::<chrono::DateTime<chrono::Utc>,_>("created_at"),
                "updated_at": row.get::<chrono::DateTime<chrono::Utc>,_>("updated_at"),
            })
        })
        .collect();
    Ok(Json(json!({ "count": keys.len(), "items": keys })))
}

pub async fn get_provider_key(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(provider): Path<String>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let row = sqlx::query(
        "SELECT pk.id, pk.tenant_id, pk.provider, pk.api_key, pk.secrets, pk.base_url, pk.metadata, pk.is_active, pk.scope, pk.created_at, pk.updated_at, ap.name AS provider_name, ap.icon AS provider_icon FROM provider_keys pk LEFT JOIN available_providers ap ON ap.key = pk.provider WHERE pk.tenant_id = $1 AND pk.provider = $2"
    ).bind(tenant_id).bind(&provider).fetch_optional(&s.db).await?.ok_or_else(|| AppError::NotFound(format!("Provider key '{}' not found", provider)))?;
    Ok(Json(json!({
        "id": row.get::<Uuid,_>("id"),
        "tenant_id": row.get::<Uuid,_>("tenant_id"),
        "provider": row.get::<String,_>("provider"),
        "api_key_masked": mask_key(&crate::secret_box::open(row.get::<Uuid,_>("tenant_id"), &row.get::<String,_>("api_key"))),
        "secrets_masked": masked_secrets(row.get::<Uuid,_>("tenant_id"), &row.get::<Value,_>("secrets")),
        "base_url": row.get::<Option<String>,_>("base_url"),
        "metadata": row.get::<Value,_>("metadata"),
        "is_active": row.get::<bool,_>("is_active"),
        "scope": row.get::<String,_>("scope"),
        "provider_name": row.get::<Option<String>,_>("provider_name"),
        "provider_icon": row.get::<Option<String>,_>("provider_icon"),
        "created_at": row.get::<chrono::DateTime<chrono::Utc>,_>("created_at"),
        "updated_at": row.get::<chrono::DateTime<chrono::Utc>,_>("updated_at"),
    })))
}

#[derive(serde::Deserialize, Debug)]
pub struct UpsertProviderKeyRequest {
    pub provider: String,
    pub api_key: String,
    /// Companion credentials beside the primary one (Stripe's publishable key + webhook signing secret,
    /// NMI's tokenization key + signing key, EPI's signing secret). Sealed VALUE BY VALUE before write
    /// (kanban t_4241f51d) and never returned in clear — reads answer `secrets_masked`.
    #[serde(default)]
    pub secrets: Option<Value>,
    pub base_url: Option<String>,
    pub metadata: Option<Value>,
    pub is_active: Option<bool>,
    pub scope: Option<String>,
}

pub async fn upsert_provider_key(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<UpsertProviderKeyRequest>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    if req.api_key.is_empty() {
        return Err(AppError::Validation("api_key is required".into()));
    }
    // One read answers both questions the write path has to ask: does the catalogue know
    // this provider at all, and is it flagged Coming Soon (migration 119) because no code
    // path in this app can spend a key stored for it?
    let catalogue: Option<(String, bool)> = sqlx::query_as(
        "SELECT name, COALESCE(coming_soon, false) FROM available_providers WHERE key = $1",
    )
    .bind(&req.provider)
    .fetch_optional(&s.db)
    .await?;
    let (provider_name, coming_soon) = match catalogue {
        Some(found) => found,
        None => {
            return Err(AppError::Validation(format!(
                "Unknown provider '{}'. Available providers can be listed at /available-providers",
                req.provider
            )))
        }
    };
    // A Coming Soon row is refused BEFORE any secret is written or replaced. The consoles
    // render it non-interactively; a client that calls the API directly must get the same
    // answer rather than storing a credential nothing can spend.
    if coming_soon {
        return Err(AppError::BadRequest(format!(
            "{} is Coming Soon and cannot be connected yet - nothing in CoreSwift reads its key.",
            provider_name
        )));
    }
    let metadata = req.metadata.unwrap_or(json!({}));
    let scope = req.scope.unwrap_or_else(|| "tenant".to_string());
    // `scope = 'platform'` is the shared FLEET credential (kanban t_5fe3ab07, migration 315): it
    // is written from the admin console and read in the Service scope, so a workspace that holds
    // the platform workspace's own id could otherwise plant or replace the key every workspace
    // sends with. Only a platform admin may write it, and no caller may overwrite an existing
    // platform row through this generic endpoint.
    let existing_scope: Option<String> = sqlx::query_scalar(
        "SELECT scope FROM provider_keys WHERE tenant_id = $1 AND provider = $2",
    )
    .bind(tenant_id)
    .bind(&req.provider)
    .fetch_optional(&s.db)
    .await?;
    if scope == "platform" || existing_scope.as_deref() == Some("platform") {
        let admin = crate::auth::platform_admin::is_platform_admin(&s.db, &c.sub).await?;
        if !admin {
            return Err(AppError::ForbiddenReason(
                "the shared fleet credential can only be changed from the platform admin console"
                    .into(),
            ));
        }
    }

    // A client that round-trips the value it was shown would otherwise overwrite the real secret with
    // the MASK. If the submitted value is exactly the mask of what is already stored, keep the stored
    // secret and only update the rest of the row.
    let existing: Option<(String, Value)> = sqlx::query_as(
        "SELECT api_key, secrets FROM provider_keys WHERE tenant_id = $1 AND provider = $2",
    )
    .bind(tenant_id)
    .bind(&req.provider)
    .fetch_optional(&s.db)
    .await?;
    let submitted_is_mask = existing
        .as_ref()
        .map(|(cur, _)| {
            let cur_plain = crate::secret_box::open(tenant_id, cur);
            !cur_plain.is_empty() && mask_key(&cur_plain) == req.api_key
        })
        .unwrap_or(false);
    // Encrypt at rest (CS-21). Reads go through `secret_box::open`, which also understands a legacy
    // plaintext row, so this is safe on a database that has not been backfilled yet.
    let stored_secret = if submitted_is_mask {
        existing
            .as_ref()
            .map(|(cur, _)| cur.clone())
            .unwrap_or_default()
    } else {
        crate::secret_box::seal(tenant_id, &req.api_key)?
    };
    // The companions follow the same rule, one sealed value each. A blank field keeps what is stored.
    let stored_companions = merge_secrets(
        tenant_id,
        existing.as_ref().map(|(_, companions)| companions),
        req.secrets.as_ref(),
    )?;
    let row = sqlx::query(
        "INSERT INTO provider_keys (tenant_id, provider, api_key, base_url, metadata, is_active, scope, secrets) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT (tenant_id, provider) DO UPDATE SET api_key = EXCLUDED.api_key, base_url = COALESCE(EXCLUDED.base_url, provider_keys.base_url), metadata = CASE WHEN EXCLUDED.metadata = '{}'::jsonb THEN provider_keys.metadata ELSE EXCLUDED.metadata END, is_active = COALESCE(EXCLUDED.is_active, provider_keys.is_active), scope = EXCLUDED.scope, secrets = EXCLUDED.secrets, updated_at = NOW() RETURNING id, tenant_id, provider, api_key, secrets, base_url, metadata, is_active, scope, created_at, updated_at"
    ).bind(tenant_id).bind(&req.provider).bind(&stored_secret).bind(&req.base_url).bind(&metadata).bind(req.is_active.unwrap_or(true)).bind(&scope).bind(&stored_companions).fetch_one(&s.db).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": row.get::<Uuid,_>("id"),
            "tenant_id": row.get::<Uuid,_>("tenant_id"),
            "provider": row.get::<String,_>("provider"),
            "api_key_masked": mask_key(&crate::secret_box::open(row.get::<Uuid,_>("tenant_id"), &row.get::<String,_>("api_key"))),
            "secrets_masked": masked_secrets(row.get::<Uuid,_>("tenant_id"), &row.get::<Value,_>("secrets")),
            "base_url": row.get::<Option<String>,_>("base_url"),
            "metadata": row.get::<Value,_>("metadata"),
            "is_active": row.get::<bool,_>("is_active"),
            "scope": row.get::<String,_>("scope"),
            "created_at": row.get::<chrono::DateTime<chrono::Utc>,_>("created_at"),
            "updated_at": row.get::<chrono::DateTime<chrono::Utc>,_>("updated_at"),
        })),
    ))
}

#[derive(serde::Deserialize, Debug)]
pub struct UpdateProviderKeyRequest {
    pub is_active: Option<bool>,
    pub base_url: Option<String>,
    pub metadata: Option<Value>,
}

/// PATCH /provider-keys/:provider — enable/disable (or re-point) a stored key WITHOUT
/// resending the secret.
///
/// GET only ever returns `api_key_masked`, so a UI toggle has no way to round-trip the
/// real secret, and the only other write path is the upsert — which rejects an empty
/// `api_key` by design. That left "toggle this connection" impossible to implement
/// from any client, so the Integration Center could show a key but never switch it off.
pub async fn update_provider_key(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(provider): Path<String>,
    Json(req): Json<UpdateProviderKeyRequest>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let row = sqlx::query(
        "UPDATE provider_keys SET is_active = COALESCE($1, is_active), base_url = COALESCE($2, base_url), metadata = COALESCE($3, metadata), updated_at = NOW() WHERE tenant_id = $4 AND provider = $5 RETURNING id, tenant_id, provider, api_key, secrets, base_url, metadata, is_active, scope, created_at, updated_at"
    )
    .bind(req.is_active)
    .bind(req.base_url.as_deref())
    .bind(req.metadata.as_ref())
    .bind(tenant_id)
    .bind(&provider)
    .fetch_optional(&s.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Provider key '{}' not found", provider)))?;

    Ok(Json(json!({
        "id": row.get::<Uuid,_>("id"),
        "tenant_id": row.get::<Uuid,_>("tenant_id"),
        "provider": row.get::<String,_>("provider"),
        "api_key_masked": mask_key(&crate::secret_box::open(row.get::<Uuid,_>("tenant_id"), &row.get::<String,_>("api_key"))),
        "secrets_masked": masked_secrets(row.get::<Uuid,_>("tenant_id"), &row.get::<Value,_>("secrets")),
        "base_url": row.get::<Option<String>,_>("base_url"),
        "metadata": row.get::<Value,_>("metadata"),
        "is_active": row.get::<bool,_>("is_active"),
        "scope": row.get::<String,_>("scope"),
        "created_at": row.get::<chrono::DateTime<chrono::Utc>,_>("created_at"),
        "updated_at": row.get::<chrono::DateTime<chrono::Utc>,_>("updated_at"),
    })))
}

pub async fn delete_provider_key(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(provider): Path<String>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::middleware::require_account_admin(&c)?;
    let tenant_id = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let result = sqlx::query("DELETE FROM provider_keys WHERE tenant_id = $1 AND provider = $2")
        .bind(tenant_id)
        .bind(&provider)
        .execute(&s.db)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Provider key '{}' not found",
            provider
        )));
    }
    Ok(Json(json!({ "deleted": true, "provider": provider })))
}
