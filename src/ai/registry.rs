//! The AI provider REGISTRY — providers are data, not code.
//!
//! David, 2026-12-08: "give them multiple options not just Claude but deep seek Kimi, Gemini pretty
//! much all the major ones." Before this module the provider set was a literal in `router.rs`
//! (`["deepseek", "openai", "anthropic"]`) with a fixed endpoint, a fixed model and a fixed wire
//! shape per name, and `provider_keys` only recognised those four names. A new provider meant
//! editing Rust.
//!
//! Now the registry table `ai_providers` says, per provider, which WIRE SHAPE its API speaks
//! (`adapter`), where it lives (`base_url`), its default model and the models it offers, and whether
//! it is the owner's own (the Claude subscription bridge). Four adapters cover every provider:
//!
//! * `openai`    — `POST {base}/chat/completions` (OpenAI, DeepSeek, Kimi, Grok, Mistral, Groq,
//!                 OpenRouter, Together, Perplexity, and any custom OpenAI-compatible host)
//! * `anthropic` — `POST {base}/v1/messages`
//! * `gemini`    — `POST {base}/models/{model}:generateContent`
//! * `bridge`    — the owner-only Claude subscription bridge on `127.0.0.1:8123`
//!
//! A workspace chooses a provider and a model; its key lives, sealed, in `provider_keys` (the one
//! credential store this app has). Because a customer workspace must never reach the owner's
//! subscription, `owner_only` is enforced HERE and in the handlers — by refusing with a sentence,
//! never by hiding a control (a hidden control is not an enforcement).

use serde::Serialize;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// One row of the registry.
#[derive(Debug, Clone, Serialize)]
pub struct AiProvider {
    pub key: String,
    pub label: String,
    /// `openai` | `anthropic` | `gemini` | `bridge`
    pub adapter: String,
    pub base_url: String,
    pub model_default: String,
    pub models: Vec<String>,
    pub base_url_editable: bool,
    pub owner_only: bool,
    pub key_required: bool,
    pub note: Option<String>,
    pub sort_order: i32,
}

impl AiProvider {
    /// The sentence a customer reads when they ask for a provider that is not theirs to use.
    pub fn owner_only_sentence(&self) -> String {
        format!(
            "{} runs on the owner's own subscription and is not available to a customer workspace. \
             Connect your own {} API key instead.",
            self.label,
            if self.adapter == "bridge" {
                "Anthropic"
            } else {
                &self.label
            }
        )
    }
}

/// Every provider in the registry, in the order the screen paints them.
pub async fn all(db: &PgPool) -> Vec<AiProvider> {
    let rows = sqlx::query(
        "SELECT key, label, adapter, base_url, model_default, models, base_url_editable,
                owner_only, key_required, note, sort_order
           FROM ai_providers
          ORDER BY sort_order, key",
    )
    .fetch_all(db)
    .await;

    let rows = match rows {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "the AI provider registry could not be read");
            return Vec::new();
        }
    };

    rows.into_iter()
        .map(|r| AiProvider {
            key: r.get("key"),
            label: r.get("label"),
            adapter: r.get("adapter"),
            base_url: r.get("base_url"),
            model_default: r.get("model_default"),
            // text[] in the database (the architecture standard keeps jsonb for versioned bodies),
            // decoded here as a plain list of model names.
            models: r.try_get::<Vec<String>, _>("models").unwrap_or_default(),
            base_url_editable: r.get("base_url_editable"),
            owner_only: r.get("owner_only"),
            key_required: r.get("key_required"),
            note: r.try_get("note").ok(),
            sort_order: r.get("sort_order"),
        })
        .collect()
}

/// One provider by key, or `None` — an unknown key is not an error the caller should have to guess at.
pub async fn get(db: &PgPool, key: &str) -> Option<AiProvider> {
    all(db)
        .await
        .into_iter()
        .find(|p| p.key.eq_ignore_ascii_case(key))
}

/// A provider this workspace can actually call right now: the registry row, the credential, the
/// model and the base URL that apply to it.
#[derive(Debug, Clone)]
pub struct Runtime {
    pub provider: AiProvider,
    pub api_key: Option<String>,
    pub model: String,
    pub base_url: String,
    /// True when the PLATFORM's credential answered (no key of the workspace's own) — this spends
    /// the platform's money, and is recorded as such.
    pub on_platform: bool,
    /// True when this base URL came from the WORKSPACE's own `provider_keys` row (only the Custom
    /// provider may set one) on a NON-owner workspace. Those calls are tenant-supplied outbound and
    /// get the S7 rules; the owner's own workspace is exempt because its custom endpoint is the
    /// local model server beside this app (measured: http://127.0.0.1:8300/v1).
    pub public_only: bool,
}

/// What the workspace chose, and the order in which its own providers will be tried.
#[derive(Debug, Clone)]
pub struct Workspace {
    pub chosen: Option<String>,
    pub owner: bool,
    /// In try order: the chosen provider first, then the rest of the workspace's own, by registry order.
    pub runtimes: Vec<Runtime>,
}

/// The workspace's own, active credential row for one provider (sealed key, base URL, model).
struct KeyRow {
    provider: String,
    api_key: String,
    base_url: Option<String>,
    model: Option<String>,
    is_active: bool,
}

async fn key_rows(db: &PgPool, tenant_id: Uuid) -> Vec<KeyRow> {
    let rows = sqlx::query(
        "SELECT provider, api_key, base_url, model, is_active
           FROM provider_keys
          WHERE tenant_id = $1 AND api_key <> ''
          ORDER BY updated_at DESC",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await
    .unwrap_or_default();

    rows.into_iter()
        .map(|r| KeyRow {
            provider: r.get::<String, _>("provider").to_ascii_lowercase(),
            api_key: r.get("api_key"),
            base_url: r.try_get("base_url").ok().flatten(),
            model: r.try_get("model").ok().flatten(),
            is_active: r.try_get("is_active").ok().unwrap_or(true),
        })
        .collect()
}

/// True when this workspace is the OWNER's own (a portfolio company), the only kind of workspace
/// allowed to use the owner's Claude subscription.
///
/// Two independent signals, either is enough: `tenants.is_portfolio` (the product's own marker) and
/// the bridge's own allowlist (`/opt/swift/secure/ai-bridge.env` → `AI_BRIDGE_WORKSPACES`, surfaced
/// to this app as the same env var). The bridge checks the same allowlist independently, so a bug
/// here cannot spend the owner's plan on a customer.
pub async fn is_owner_workspace(db: &PgPool, tenant_id: Uuid) -> bool {
    let listed = std::env::var("AI_BRIDGE_WORKSPACES")
        .map(|v| {
            v.split(',')
                .any(|s| s.trim().eq_ignore_ascii_case(&tenant_id.to_string()))
        })
        .unwrap_or(false);
    if listed {
        return true;
    }
    sqlx::query_scalar::<_, bool>("SELECT coalesce(is_portfolio, false) FROM tenants WHERE id = $1")
        .bind(tenant_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

fn env_nonempty(var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The workspace's configuration, resolved. One query for the choice, one for its keys, one for the
/// registry — small and per-call, because a rotated key must take effect without a restart.
pub async fn load(db: &PgPool, tenant_id: Uuid) -> Workspace {
    let providers = all(db).await;
    let owner = is_owner_workspace(db, tenant_id).await;

    // The workspace's choice lives on its own `tenants` row, so this is the same row the account is
    // resolved from — never a second table that can drift.
    let chosen: Option<String> =
        sqlx::query_scalar::<_, Option<String>>("SELECT ai_provider FROM tenants WHERE id = $1")
            .bind(tenant_id)
            .fetch_optional(db)
            .await
            .ok()
            .flatten()
            .flatten();

    let rows = key_rows(db, tenant_id).await;
    let mut runtimes = Vec::new();

    for provider in &providers {
        let row = rows.iter().find(|r| r.provider == provider.key);
        let (api_key, on_platform, row_active) = match row {
            Some(r) => {
                let plain = crate::secret_box::open(tenant_id, &r.api_key);
                let plain = plain.trim().to_string();
                if plain.is_empty() {
                    (None, false, r.is_active)
                } else {
                    (Some(plain), false, r.is_active)
                }
            }
            None => (
                crate::provider_keys::platform_key_for(&provider.key),
                true,
                true,
            ),
        };

        // The owner's subscription is spent on the OWNER's account, so every call through it is
        // recorded as a platform-key call even though no key was involved.
        let on_platform = on_platform || provider.adapter == "bridge";

        let configured = if provider.key_required {
            api_key.is_some() && row_active
        } else {
            // The bridge carries no customer key: its own host token authenticates the call.
            owner
        };
        if !configured {
            continue;
        }
        if provider.owner_only && !owner {
            // Enforced, not hidden: it simply is not part of a customer workspace's chain.
            continue;
        }

        // A base URL that came from the workspace's own row is TENANT-SUPPLIED outbound, so it gets
        // the S7 rules at send time. The owner's workspace is exempt: its custom endpoint is the
        // model server on this host.
        let public_only = is_public_only(
            row.and_then(|r| r.base_url.as_deref())
                .map(|b| !b.trim().is_empty())
                .unwrap_or(false),
            owner,
        );
        let base_url = row
            .and_then(|r| r.base_url.clone())
            .filter(|b| !b.trim().is_empty())
            .unwrap_or_else(|| provider.base_url.clone());
        let model = row
            .and_then(|r| r.model.clone())
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| provider.model_default.clone());

        runtimes.push(Runtime {
            provider: provider.clone(),
            api_key,
            model,
            base_url,
            on_platform,
            public_only,
        });
    }

    if let Some(c) = &chosen {
        if let Some(idx) = runtimes
            .iter()
            .position(|r| r.provider.key.eq_ignore_ascii_case(c))
        {
            let first = runtimes.remove(idx);
            runtimes.insert(0, first);
        }
    }

    Workspace {
        chosen,
        owner,
        runtimes,
    }
}

/// One runtime by provider key, for the Test button: the same resolution, but it answers WHY when a
/// provider cannot be called instead of quietly returning nothing.
pub async fn runtime_for(db: &PgPool, tenant_id: Uuid, key: &str) -> Result<Runtime, String> {
    let provider = get(db, key)
        .await
        .ok_or_else(|| format!("There is no AI provider called '{}'.", key))?;
    let owner = is_owner_workspace(db, tenant_id).await;
    if provider.owner_only && !owner {
        return Err(provider.owner_only_sentence());
    }

    let row = key_rows(db, tenant_id)
        .await
        .into_iter()
        .find(|r| r.provider == provider.key);
    let api_key = match &row {
        Some(r) => {
            let plain = crate::secret_box::open(tenant_id, &r.api_key);
            let plain = plain.trim().to_string();
            if plain.is_empty() {
                None
            } else {
                Some(plain)
            }
        }
        None => crate::provider_keys::platform_key_for(&provider.key),
    };
    let on_platform = (row.is_none() && api_key.is_some()) || provider.adapter == "bridge";

    if provider.key_required && api_key.is_none() {
        return Err(format!(
            "No {} key is connected yet, so there is nothing to test.",
            provider.label
        ));
    }

    let public_only = is_public_only(
        row.as_ref()
            .and_then(|r| r.base_url.as_deref())
            .map(|b| !b.trim().is_empty())
            .unwrap_or(false),
        owner,
    );
    let base_url = row
        .as_ref()
        .and_then(|r| r.base_url.clone())
        .filter(|b| !b.trim().is_empty())
        .unwrap_or_else(|| provider.base_url.clone());
    if base_url.trim().is_empty() {
        return Err(format!(
            "{} needs a base URL (the address of your model server) before it can be called.",
            provider.label
        ));
    }
    let model = row
        .as_ref()
        .and_then(|r| r.model.clone())
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| provider.model_default.clone());
    if model.trim().is_empty() {
        return Err(format!(
            "{} needs a model name before it can be called.",
            provider.label
        ));
    }

    Ok(Runtime {
        provider,
        api_key,
        model,
        base_url,
        on_platform,
        public_only,
    })
}

/// What one model call returned.
pub struct Answer {
    pub text: String,
    pub tokens_in: i32,
    pub tokens_out: i32,
}

fn http() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(ai_timeout())
        .build()
        .map_err(|e| format!("could not build an HTTP client: {}", e))
}

/// How long one provider call may take (the whole exchange, not just the dial).
fn ai_timeout() -> std::time::Duration {
    std::time::Duration::from_secs(
        std::env::var("AI_PROVIDER_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(45),
    )
}

/// How much of a provider response this app is willing to hold. A completion inside `max_tokens`
/// is a few hundred KB at worst; the cap exists because a workspace can point its OWN endpoint at
/// a host that streams for ever, and the response is then attacker-sized (measured 2026-12-10: a
/// 32 MB chunked body was buffered whole, twice, on the live binary).
const MAX_PROVIDER_BODY_BYTES: usize = 4 * 1024 * 1024;
/// The error path only ever shows 240 characters of the provider's sentence, so it reads even less.
const MAX_PROVIDER_ERROR_BYTES: usize = 64 * 1024;

/// Read a provider body under the cap, then parse it.
async fn json_body(label: &str, resp: reqwest::Response) -> Result<serde_json::Value, String> {
    let bytes = crate::security::ssrf::read_body_capped(resp, MAX_PROVIDER_BODY_BYTES)
        .await
        .map_err(|e| match e {
            crate::errors::AppError::BadRequest(_) => format!(
                "{label} sent a response larger than {} MB; this app will not read it.",
                MAX_PROVIDER_BODY_BYTES / (1024 * 1024)
            ),
            other => format!("{label} sent a response this app could not read: {other}"),
        })?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{label} returned unreadable JSON: {e}"))
}

/// The S7 decision, in one place: a base URL that came from the WORKSPACE's own row is
/// tenant-supplied outbound, unless the workspace is the owner's own.
fn is_public_only(tenant_supplied: bool, owner: bool) -> bool {
    tenant_supplied && !owner
}

/// The HTTP client for one provider call.
///
/// A workspace's OWN endpoint (only the Custom provider may set a base URL) is tenant-supplied
/// outbound, so it goes through the S7 guard: https only, every resolved address checked, the
/// validated address pinned so a name cannot rebind between the check and the socket, redirects off.
/// The owner's own workspace keeps the plain client because its custom endpoint is the model server
/// on this host, and the registry's own defaults (api.openai.com, the sibling bridge) are ours.
async fn client_for(rt: &Runtime, url: &str) -> Result<reqwest::Client, String> {
    if !rt.public_only {
        return http();
    }
    crate::security::ssrf::pinned_client(url, ai_timeout())
        .await
        .map(|(_, client)| client)
        .map_err(|e| {
            let why = e.to_string().replace("webhook_url", "your custom endpoint");
            format!(
                "The custom endpoint was refused by the outbound guard, so nothing was sent: {}",
                why
            )
        })
}

/// A provider's own error text, short enough to show a customer: the status line plus the first
/// slice of its message. Never the request, so a key cannot ride out in an error.
async fn provider_error(label: &str, resp: reqwest::Response) -> String {
    let status = resp.status();
    // A provider's ERROR body is attacker-sized too, and only 240 characters of it are shown.
    let body = match crate::security::ssrf::read_body_capped(resp, MAX_PROVIDER_ERROR_BYTES).await {
        Ok(bytes) => String::from_utf8_lossy(&bytes).to_string(),
        Err(_) => "its error body was too large to read and was not shown".to_string(),
    };
    let cut: String = body.chars().take(240).collect();
    let cut = cut.split_whitespace().collect::<Vec<_>>().join(" ");
    if cut.is_empty() {
        format!("{} answered {} with no message.", label, status)
    } else {
        format!("{} answered {}: {}", label, status, cut)
    }
}

/// THE ONE DISPATCH: call the provider this runtime names, in the wire shape its adapter speaks.
pub async fn draft(
    tenant_id: Uuid,
    rt: &Runtime,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<Answer, String> {
    match rt.provider.adapter.as_str() {
        "openai" => call_openai_shape(rt, system, user, max_tokens).await,
        "anthropic" => call_anthropic_shape(rt, system, user, max_tokens).await,
        "gemini" => call_gemini_shape(rt, system, user, max_tokens).await,
        "bridge" => call_bridge(tenant_id, rt, system, user, max_tokens).await,
        other => Err(format!(
            "{} is registered with an adapter this build does not know ('{}').",
            rt.provider.label, other
        )),
    }
}

fn join_base(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

async fn call_openai_shape(
    rt: &Runtime,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<Answer, String> {
    let key = rt.api_key.as_deref().unwrap_or("");
    if key.is_empty() {
        return Err(format!("No {} key is connected.", rt.provider.label));
    }
    let url = join_base(&rt.base_url, "chat/completions");
    let payload = serde_json::json!({
        "model": rt.model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ],
        "max_tokens": max_tokens,
        "temperature": 0.7,
        "stream": false
    });

    let resp = client_for(rt, &url)
        .await?
        .post(&url)
        .header("Authorization", format!("Bearer {}", key))
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("{} could not be reached: {}", rt.provider.label, e))?;

    if !resp.status().is_success() {
        return Err(provider_error(&rt.provider.label, resp).await);
    }
    let body = json_body(&rt.provider.label, resp).await?;

    let text = body["choices"][0]["message"]["content"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| format!("{} returned no text.", rt.provider.label))?;
    Ok(Answer {
        text,
        tokens_in: body["usage"]["prompt_tokens"].as_i64().unwrap_or(0) as i32,
        tokens_out: body["usage"]["completion_tokens"].as_i64().unwrap_or(0) as i32,
    })
}

async fn call_anthropic_shape(
    rt: &Runtime,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<Answer, String> {
    let key = rt.api_key.as_deref().unwrap_or("");
    if key.is_empty() {
        return Err("No Anthropic key is connected.".to_string());
    }
    let url = join_base(&rt.base_url, "v1/messages");
    let payload = serde_json::json!({
        "model": rt.model,
        "max_tokens": max_tokens,
        "system": system,
        "messages": [{"role": "user", "content": user}]
    });

    let resp = client_for(rt, &url)
        .await?
        .post(&url)
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("{} could not be reached: {}", rt.provider.label, e))?;

    if !resp.status().is_success() {
        return Err(provider_error(&rt.provider.label, resp).await);
    }
    let body = json_body(&rt.provider.label, resp).await?;

    let text = body["content"][0]["text"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| format!("{} returned no text.", rt.provider.label))?;
    Ok(Answer {
        text,
        tokens_in: body["usage"]["input_tokens"].as_i64().unwrap_or(0) as i32,
        tokens_out: body["usage"]["output_tokens"].as_i64().unwrap_or(0) as i32,
    })
}

async fn call_gemini_shape(
    rt: &Runtime,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<Answer, String> {
    let key = rt.api_key.as_deref().unwrap_or("");
    if key.is_empty() {
        return Err("No Gemini key is connected.".to_string());
    }
    let url = join_base(
        &rt.base_url,
        &format!("models/{}:generateContent", rt.model),
    );
    let payload = serde_json::json!({
        "system_instruction": {"parts": [{"text": system}]},
        "contents": [{"role": "user", "parts": [{"text": user}]}],
        "generationConfig": {"maxOutputTokens": max_tokens, "temperature": 0.7}
    });

    let resp = client_for(rt, &url)
        .await?
        .post(&url)
        .header("x-goog-api-key", key)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("{} could not be reached: {}", rt.provider.label, e))?;

    if !resp.status().is_success() {
        return Err(provider_error(&rt.provider.label, resp).await);
    }
    let body = json_body(&rt.provider.label, resp).await?;

    // Gemini may split the answer over several parts; a candidate can also be blocked, which this
    // reports as such instead of as an empty answer.
    let text = body["candidates"][0]["content"]["parts"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            format!(
                "{} returned no text (finish reason: {}).",
                rt.provider.label,
                body["candidates"][0]["finishReason"]
                    .as_str()
                    .unwrap_or("unknown")
            )
        })?;
    Ok(Answer {
        text,
        tokens_in: body["usageMetadata"]["promptTokenCount"]
            .as_i64()
            .unwrap_or(0) as i32,
        tokens_out: body["usageMetadata"]["candidatesTokenCount"]
            .as_i64()
            .unwrap_or(0) as i32,
    })
}

/// The owner's Claude subscription, through the bridge on this host. The bridge authenticates with
/// its own token and checks its own workspace allowlist, so this call cannot reach a customer.
async fn call_bridge(
    tenant_id: Uuid,
    rt: &Runtime,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<Answer, String> {
    let token = env_nonempty("AI_BRIDGE_TOKEN").ok_or_else(|| {
        "The Claude subscription bridge has no token configured on this server.".to_string()
    })?;
    let base = env_nonempty("AI_BRIDGE_URL").unwrap_or_else(|| rt.base_url.clone());
    let url = join_base(&base, "draft");

    // Claude Code ABORTS a turn that passes its output ceiling instead of truncating it, so the
    // bridge floors `max_tokens` at 1024 and refuses to run below 64. Ask for a usable ceiling on
    // every call: a short prompt with a 32-token ceiling produced
    // "API Error: … exceeded the 400 output token maximum" on the live box.
    let max_tokens = max_tokens.max(900);

    let payload = serde_json::json!({
        "workspace_id": tenant_id,
        "system": system,
        "prompt": user,
        "model": rt.model,
        "max_tokens": max_tokens
    });

    let resp = client_for(rt, &url)
        .await?
        .post(&url)
        .header("Authorization", format!("Bearer {}", token))
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("The Claude subscription bridge could not be reached: {}", e))?;

    let status = resp.status();
    // The bridge is our own host, but it is read under the same cap so one code path cannot drift.
    let body: serde_json::Value = json_body("The Claude subscription bridge", resp)
        .await
        .unwrap_or_else(|why| serde_json::json!({ "detail": why }));

    if !status.is_success() {
        let why = body["error"]
            .as_str()
            .or_else(|| body["detail"].as_str())
            .unwrap_or("the bridge refused the request");
        return Err(format!(
            "The Claude subscription bridge answered {}: {}",
            status, why
        ));
    }

    let text = body["text"]
        .as_str()
        .or_else(|| body["output"].as_str())
        .or_else(|| body["answer"].as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "The Claude subscription bridge returned no text.".to_string())?;
    Ok(Answer {
        text,
        tokens_in: body["tokens_in"].as_i64().unwrap_or(0) as i32,
        tokens_out: body["tokens_out"].as_i64().unwrap_or(0) as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::is_public_only;

    #[test]
    fn a_customer_custom_endpoint_is_public_only() {
        // This is the case the guard exists for: a customer sets provider_keys.base_url.
        assert!(is_public_only(true, false));
    }

    #[test]
    fn the_owners_own_endpoint_and_registry_defaults_are_not() {
        // The owner's custom endpoint is the model server on this host (http://127.0.0.1:8300/v1).
        assert!(!is_public_only(true, true));
        // A provider that the customer may NOT set a base URL for keeps the registry's own address.
        assert!(!is_public_only(false, false));
        assert!(!is_public_only(false, true));
    }
}
