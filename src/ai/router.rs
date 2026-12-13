//! AI Provider Router — routes AI requests to the provider THIS WORKSPACE chose.
//!
//! The provider set is DATA (the `ai_providers` registry, see `ai/registry.rs`): which providers
//! exist, their wire shape, their endpoint and their model all come from that table, and the
//! workspace's own selection comes from `ai_workspace_settings` plus its sealed keys in
//! `provider_keys`. Nothing about a provider is compiled in here any more — the previous version
//! hardcoded `deepseek -> openai -> anthropic` with a fixed endpoint and model per name.
//!
//! The fallback chain is the workspace's OWN configured providers, in registry order, with the one
//! it chose first. An account with no key of its own runs on the platform credential where one
//! exists, and that is recorded on every usage row as `platform_key = true` — the difference between
//! our bill and the customer's.

use uuid::Uuid;

/// One answered call, with the facts a caller needs to record on ITS OWN row: which provider and
/// model answered, and how many tokens it cost. `route_to_llm_tracked` throws these away because
/// most features only want the text; the operator agents' drafts store them per draft, so the
/// console can say what one draft cost (kanban t_ab92eb5a).
pub struct TrackedAnswer {
    pub text: String,
    pub provider: String,
    pub model: String,
    pub tokens_in: i32,
    pub tokens_out: i32,
}

/// Route a prompt to the workspace's own provider chain, and record who paid for it.
///
/// This is the entry point every feature uses. Each attempt writes a row to `ai_usage` — including
/// the failures, because a provider refusing OUR credential is precisely what an operator needs to
/// see. `platform_key` on the row says whether the workspace's own credential or the platform's
/// paid, which is the difference between a customer's cost and ours.
pub async fn route_to_llm_tracked(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    feature: &str,
    primary: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    route_to_llm_tracked_usage(db, tenant_id, feature, primary, system_prompt, user_prompt)
        .await
        .map(|a| a.text)
}

/// The same call, answering with the provider, the model and the token counts as well as the text.
/// ONE implementation: [`route_to_llm_tracked`] is this function with the metadata dropped, so the
/// fallback chain, the platform-key accounting and the usage ledger cannot drift between them.
pub async fn route_to_llm_tracked_usage(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    feature: &str,
    primary: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<TrackedAnswer, String> {
    let ws = crate::ai::registry::load(db, tenant_id).await;

    // THE ASKED-FOR PROVIDER GOES FIRST — but only if this workspace can actually call it. The
    // parameter used to be accepted and ignored, so a feature that asked for another provider
    // silently got the default one. Ordering after that is the workspace's own registry order, with
    // its chosen provider already promoted by `registry::load`.
    let mut runtimes = ws.runtimes;
    if let Some(idx) = runtimes
        .iter()
        .position(|r| r.provider.key.eq_ignore_ascii_case(primary))
    {
        let first = runtimes.remove(idx);
        runtimes.insert(0, first);
    }

    if runtimes.is_empty() {
        // One sentence for every AI surface when nothing is connected, so the customer is never
        // left reading a provider's raw error instead of "connect a key".
        return Err(crate::ai::handlers::NO_AI_KEY_SENTENCE.to_string());
    }

    let mut last_err = String::from("no model provider answered");
    // Bounded: a chain of ten providers is a slower answer, not a better one.
    for rt in runtimes.into_iter().take(4) {
        let provider = rt.provider.key.clone();
        let model = rt.model.clone();
        let on_platform = rt.on_platform;

        match crate::ai::registry::draft(tenant_id, &rt, system_prompt, user_prompt, 500).await {
            Ok(answer) => {
                record_usage(
                    db,
                    tenant_id,
                    feature,
                    &provider,
                    &model,
                    answer.tokens_in,
                    answer.tokens_out,
                    on_platform,
                    true,
                    None,
                )
                .await;
                tracing::info!(provider = %provider, model = %model, feature, on_platform, "LLM call succeeded");
                return Ok(TrackedAnswer {
                    text: answer.text,
                    provider,
                    model,
                    tokens_in: answer.tokens_in,
                    tokens_out: answer.tokens_out,
                });
            }
            Err(e) => {
                record_usage(
                    db,
                    tenant_id,
                    feature,
                    &provider,
                    &model,
                    0,
                    0,
                    on_platform,
                    false,
                    Some(&e),
                )
                .await;
                tracing::warn!(provider = %provider, feature, error = %e, "LLM provider failed, trying next");
                last_err = e;
            }
        }
    }

    Err(last_err)
}

/// Write one usage row. Never fails the caller: a customer's reply must not be lost because a tally could
/// not be written.
#[allow(clippy::too_many_arguments)]
pub async fn record_usage(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    feature: &str,
    provider: &str,
    model: &str,
    tokens_in: i32,
    tokens_out: i32,
    platform_key: bool,
    ok: bool,
    detail: Option<&str>,
) {
    if let Err(e) = sqlx::query(
        "INSERT INTO ai_usage (tenant_id, feature, provider, model, tokens_in, tokens_out,
                               platform_key, ok, detail)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(tenant_id)
    .bind(feature)
    .bind(provider)
    .bind(model)
    .bind(tokens_in)
    .bind(tokens_out)
    .bind(platform_key)
    .bind(ok)
    .bind(detail)
    .execute(db)
    .await
    {
        tracing::warn!(error = %e, "an AI usage row could not be written");
    }
}

/// Use AI to compose a personalized follow-up message with fallback chain.
///
/// Falls back to the deterministic template when no provider answers, so an account with no key still
/// gets a usable draft instead of nothing.
pub async fn ai_compose_follow_up(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    contact_name: &str,
    business_name: &str,
    context: &str,
    health_score: i32,
    num_signals: i32,
) -> String {
    let system = "You are a B2B customer success AI. Your job is to write short, personal follow-up emails that re-engage business owners without sounding robotic or salesy. Keep it under 100 words. Use their business name naturally. Never use generic phrases like 'just checking in' or 'touching base.'";

    let user = format!(
        "Write a follow-up email for:
        Contact: {contact_name}
        Business: {business_name}
        Context: {context}
        Health score: {health_score}/100
        Events recorded: {num_signals}

        The goal is to get them to take the next action in their onboarding checklist."
    );

    // TRACKED, because this is a model call somebody pays for and the usage table is the only place
    // that fact is kept. The provider is the workspace's own choice (registry order, chosen first).
    match route_to_llm_tracked(
        db,
        tenant_id,
        "ai_compose_follow_up",
        "deepseek",
        system,
        &user,
    )
    .await
    {
        Ok(text) => text,
        Err(e) => {
            tracing::warn!(error = %e, "No LLM provider answered, falling back to template");
            format!(
                "Hi {contact_name},\n\nQuick note about your {business_name} setup — \
                I noticed you're at step {} of onboarding. Want a hand finishing up? \
                Reply here and I'll help personally.\n\nBest,\nThe CRM Swift Team",
                match context {
                    "checklist_stage_2" => "2",
                    "checklist_stage_3" => "3",
                    _ => "1",
                }
            )
        }
    }
}
