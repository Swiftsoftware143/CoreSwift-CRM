//! Provider Keys module — API key management for external providers.
pub mod handlers;

use crate::AppState;
use axum::{middleware, Router};

pub fn router(state: AppState) -> Router<AppState> {
    let public = Router::new().route(
        "/available-providers",
        axum::routing::get(handlers::list_available_providers),
    );

    let protected = Router::new()
        .route(
            "/provider-keys",
            axum::routing::get(handlers::list_provider_keys).post(handlers::upsert_provider_key),
        )
        .route(
            "/provider-keys/:provider",
            axum::routing::get(handlers::get_provider_key)
                .patch(handlers::update_provider_key)
                .delete(handlers::delete_provider_key),
        )
        // Plan gating — the admin controls this module per plan
        // (the module & feature registry is the source of truth for the admin UI — see src/module_registry).
        .layer(axum::middleware::from_fn_with_state(
            crate::body_deadline::BodyReadDeadline::from_secs(state.config.body_read_deadline_secs),
            crate::body_deadline::body_read_deadline_middleware,
        ))
        .layer(middleware::from_fn_with_state(
            crate::features::FeatureGate::new(state.db.clone(), "provider_keys", "Provider keys"),
            crate::features::gate_mw,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::middleware::auth_middleware,
        ));

    Router::new().merge(public).merge(protected)
}

/// The account's own model keys, as `{provider: plaintext key}`, read from the SEALED store.
///
/// This is the one place model credentials are looked up. The AI paths used to read
/// `tenants.settings->'ai'->'providers'` instead — a different, UNSEALED field that no screen writes, while
/// the screen that does write a key seals it here. Two stores meant a customer could enter a key, watch it
/// save, and still have no AI, with the key they typed sitting readable in a settings blob. Anything that
/// calls a model asks this function.
///
/// Settings are still read afterwards as a fallback, so an account that was configured the old way keeps
/// working; the sealed store always wins, because that is the one the console writes.
/// The model credentials for one account, and where each one came from.
///
/// THE PLATFORM FALLBACK IS EXPLICIT, NOT SILENT. An account with no key of its own used to get nothing —
/// every AI path failed at a provider nobody had configured, and the console showed an empty key list while
/// the feature simply did not work. Now the platform's own credential answers instead (when one is
/// configured), and the caller is TOLD that it did: `platform` lists those providers, so the call can be
/// recorded against our spend rather than the customer's.
pub struct ModelKeys {
    pub keys: std::collections::HashMap<String, String>,
    /// Providers answered by the PLATFORM credential — these cost us, not the account.
    pub platform: std::collections::HashSet<String>,
}

impl ModelKeys {
    /// True when this account has no credential of its own for that provider.
    pub fn on_platform_key(&self, provider: &str) -> bool {
        self.platform.contains(&provider.to_ascii_lowercase())
    }
}

/// The platform's own model credentials, by provider, from the environment.
///
/// Read once per call rather than cached: a key rotated into the environment takes effect without a
/// restart, and this runs a handful of times a minute at most, never in a hot loop.
///
/// The provider list is the REGISTRY's (`ai_providers`), not a literal here: a provider someone adds
/// a row for is one the platform fallback can also answer with, as long as its env var is set. The
/// variable name is `{PROVIDER}_API_KEY` with Google's own names for Gemini, since Google never
/// called a key `GOOGLE_API_KEY` in its AI docs.
pub fn platform_key_for(provider: &str) -> Option<String> {
    let p = provider.to_ascii_lowercase();
    let names: Vec<String> = match p.as_str() {
        "google" | "gemini" => vec!["GEMINI_API_KEY".into(), "GOOGLE_API_KEY".into()],
        // The owner's subscription is not a key; the bridge authenticates itself.
        "claude_subscription" => return None,
        other => vec![format!(
            "{}_API_KEY",
            other.to_ascii_uppercase().replace('-', "_")
        )],
    };
    names.iter().find_map(|var| {
        std::env::var(var)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

pub async fn model_keys(
    db: &sqlx::PgPool,
    tenant_id: uuid::Uuid,
) -> std::collections::HashMap<String, String> {
    model_keys_with_source(db, tenant_id).await.keys
}

/// The same lookup, with the source of each key kept.
pub async fn model_keys_with_source(db: &sqlx::PgPool, tenant_id: uuid::Uuid) -> ModelKeys {
    use std::collections::HashMap;

    let mut map = HashMap::new();

    // ONLY model providers — the ones in the AI REGISTRY (`ai_providers`). The table holds every
    // credential an account owns (mailgun, telnyx, stripe, and the model keys), and the first version
    // of this query took all of them, so an account with a mail key "had a model key" and every AI call
    // failed at a provider that was never configured. The second version listed four names here in
    // Rust; the list is the registry's now, so a provider added as a row is usable immediately.
    let rows: Vec<(uuid::Uuid, String, String)> = sqlx::query_as(
        "SELECT pk.tenant_id, pk.provider, pk.api_key FROM provider_keys pk
           JOIN ai_providers ap ON ap.key = lower(pk.provider)
          WHERE pk.tenant_id = $1 AND pk.is_active AND pk.api_key <> ''
          ORDER BY pk.updated_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();

    for (owner, provider, sealed) in rows {
        let plain = crate::secret_box::open(owner, &sealed);
        if !plain.trim().is_empty() {
            map.entry(provider.to_ascii_lowercase()).or_insert(plain);
        }
    }

    // the older field, only for an account that has nothing in the sealed store
    if map.is_empty() {
        let legacy: Option<Option<serde_json::Value>> =
            sqlx::query_scalar("SELECT settings->'ai'->'providers' FROM tenants WHERE id = $1")
                .bind(tenant_id)
                .fetch_optional(db)
                .await
                .ok()
                .flatten();
        if let Some(Some(serde_json::Value::Object(obj))) = legacy {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    if !s.trim().is_empty() {
                        map.insert(k.to_ascii_lowercase(), s.to_string());
                    }
                }
            }
        }
    }

    // THE PLATFORM FALLBACK, applied per provider and only where the account has nothing. Recorded in
    // `platform`, so a call made with our credential is billed to us in the usage table instead of
    // disappearing into a customer's totals. Tried for every registry provider the platform holds a
    // credential for — the day we add a platform key for another provider, it answers with no code
    // change here. The owner-only bridge is excluded: it is not a platform credential for customers.
    let mut platform = std::collections::HashSet::new();
    let registry_keys: Vec<String> =
        sqlx::query_scalar("SELECT key FROM ai_providers WHERE NOT owner_only ORDER BY sort_order")
            .fetch_all(db)
            .await
            .unwrap_or_default();
    if registry_keys.is_empty() {
        // Fail visibly rather than silently: an unreadable registry used to be indistinguishable from
        // "no platform key", which is exactly the silent-AI-is-off state this whole path exists to end.
        tracing::warn!(
            "the AI provider registry is empty — no platform model credential can be used"
        );
    }
    for provider in registry_keys {
        if map.contains_key(&provider) {
            continue;
        }
        if let Some(key) = platform_key_for(&provider) {
            map.insert(provider.clone(), key);
            platform.insert(provider);
        }
    }

    ModelKeys {
        keys: map,
        platform,
    }
}
