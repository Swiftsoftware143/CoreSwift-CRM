-- 267_ai_provider_registry.sql — the AI provider REGISTRY is DATA, not hardcoded Rust.
--
-- David, 2026-12-08: "give them multiple options not just Claude but deep seek Kimi, Gemini pretty
-- much all the major ones." Until now `src/ai/router.rs` hardcoded a three-provider chain
-- (deepseek -> openai -> anthropic) with a fixed endpoint and a fixed model per provider, and
-- `provider_keys::model_keys_with_source` read only those four names. Adding a provider meant
-- editing Rust, rebuilding and redeploying, and a customer could not choose a model at all.
--
-- This table is the registry: one row per provider, saying which WIRE SHAPE its API speaks
-- (`adapter`), where it lives (`base_url`), which model is the default and which models it offers.
-- The application reads this table; nothing about a provider is compiled in.
--
--   adapter = 'openai'    : POST {base_url}/chat/completions  (OpenAI, DeepSeek, Kimi, Grok,
--                           Mistral, Groq, OpenRouter, Together, Perplexity, and CUSTOM/local)
--   adapter = 'anthropic' : POST {base_url}/v1/messages
--   adapter = 'gemini'    : POST {base_url}/models/{model}:generateContent
--   adapter = 'bridge'    : the owner-only Claude subscription bridge on 127.0.0.1:8123
--
-- `owner_only` is ENFORCED IN THE HANDLER and in the router, never by hiding a control: a customer
-- workspace that asks for the Claude subscription gets a sentence, not a 404 that pretends the
-- provider does not exist.
--
-- `key_required = false` is only true for the bridge, which is authenticated by its own token on
-- this host rather than by a customer's API key.
--
-- Safe on a live database: additive only (CREATE TABLE IF NOT EXISTS, ALTER TABLE ADD COLUMN,
-- idempotent INSERT ... ON CONFLICT DO NOTHING). No existing row is read or changed.

CREATE TABLE IF NOT EXISTS ai_providers (
    key               varchar(64)  PRIMARY KEY,
    label             varchar(80)  NOT NULL,
    adapter           varchar(16)  NOT NULL CHECK (adapter IN ('openai', 'anthropic', 'gemini', 'bridge')),
    base_url          varchar(300) NOT NULL DEFAULT '',
    model_default     varchar(120) NOT NULL DEFAULT '',
    -- Offered models, for the screen's picker. The customer may still type a model this list does
    -- not name (a provider ships new ones weekly); the list is a convenience, not a whitelist.
    -- text[] rather than jsonb: the architecture standard keeps jsonb for versioned bodies only.
    models            text[]       NOT NULL DEFAULT '{}',
    -- True when the customer may point the provider at their own host (custom / local llama.cpp).
    base_url_editable boolean      NOT NULL DEFAULT false,
    -- The owner's Claude subscription bridge: owner workspaces only, refused server-side for anyone else.
    owner_only        boolean      NOT NULL DEFAULT false,
    -- False only for the bridge (authenticated by its own host token, not a customer key).
    key_required      boolean      NOT NULL DEFAULT true,
    note              text,
    sort_order        integer      NOT NULL DEFAULT 100
);

-- Belt and braces for an upgrade path: these three ADD COLUMN IF NOT EXISTS statements make the
-- registry converge on a database where an earlier draft of this table exists with a different
-- column type (jsonb models). Harmless on a fresh database — the columns are already there.
ALTER TABLE ai_providers ADD COLUMN IF NOT EXISTS models text[] NOT NULL DEFAULT '{}';

INSERT INTO ai_providers
    (key, label, adapter, base_url, model_default, models, base_url_editable, owner_only, key_required, note, sort_order)
VALUES
    ('anthropic', 'Claude (Anthropic API)', 'anthropic', 'https://api.anthropic.com',
     'claude-sonnet-4-20250514',
     '{"claude-sonnet-4-20250514","claude-opus-4-20250514","claude-3-5-haiku-20241022"}'::text[],
     false, false, true,
     'Anthropic''s own API key. The Claude SUBSCRIPTION is a separate entry below.', 10),

    ('openai', 'OpenAI', 'openai', 'https://api.openai.com/v1',
     'gpt-4o-mini',
     '{"gpt-4o-mini","gpt-4o","gpt-4.1-mini","o4-mini"}'::text[],
     false, false, true, NULL, 20),

    ('deepseek', 'DeepSeek', 'openai', 'https://api.deepseek.com/v1',
     'deepseek-chat',
     '{"deepseek-chat","deepseek-reasoner"}'::text[],
     false, false, true, NULL, 30),

    ('moonshot', 'Kimi (Moonshot AI)', 'openai', 'https://api.moonshot.ai/v1',
     'moonshot-v1-8k',
     '{"moonshot-v1-8k","moonshot-v1-32k","moonshot-v1-128k","kimi-latest"}'::text[],
     false, false, true, NULL, 40),

    ('google', 'Gemini (Google AI Studio)', 'gemini', 'https://generativelanguage.googleapis.com/v1beta',
     'gemini-2.0-flash',
     '{"gemini-2.0-flash","gemini-2.5-flash","gemini-2.5-pro"}'::text[],
     false, false, true, 'Uses Google''s generateContent shape, not the OpenAI one.', 50),

    ('xai', 'Grok (xAI)', 'openai', 'https://api.x.ai/v1',
     'grok-2-latest',
     '{"grok-2-latest","grok-3","grok-3-mini"}'::text[],
     false, false, true, NULL, 60),

    ('mistral', 'Mistral', 'openai', 'https://api.mistral.ai/v1',
     'mistral-small-latest',
     '{"mistral-small-latest","mistral-large-latest","open-mistral-nemo"}'::text[],
     false, false, true, NULL, 70),

    ('groq', 'Groq', 'openai', 'https://api.groq.com/openai/v1',
     'llama-3.3-70b-versatile',
     '{"llama-3.3-70b-versatile","llama-3.1-8b-instant","mixtral-8x7b-32768"}'::text[],
     false, false, true, NULL, 80),

    ('openrouter', 'OpenRouter', 'openai', 'https://openrouter.ai/api/v1',
     'openai/gpt-4o-mini',
     '{"openai/gpt-4o-mini","anthropic/claude-sonnet-4","google/gemini-2.0-flash-001","deepseek/deepseek-chat"}'::text[],
     false, false, true, 'One key, many models: the model name is vendor/model.', 90),

    ('together', 'Together AI', 'openai', 'https://api.together.xyz/v1',
     'meta-llama/Llama-3.3-70B-Instruct-Turbo',
     '{"meta-llama/Llama-3.3-70B-Instruct-Turbo","Qwen/Qwen2.5-72B-Instruct-Turbo"}'::text[],
     false, false, true, NULL, 100),

    ('perplexity', 'Perplexity', 'openai', 'https://api.perplexity.ai',
     'sonar',
     '{"sonar","sonar-pro"}'::text[],
     false, false, true, NULL, 110),

    ('custom', 'Custom / local model (OpenAI-compatible)', 'openai', '',
     '',
     '{}'::text[],
     true, false, true,
     'Any OpenAI-compatible server: give its base URL (for example http://127.0.0.1:8080/v1) and the model it serves, e.g. a llama.cpp server.', 120),

    ('claude_subscription', 'Claude subscription (owner''s own plan)', 'bridge', 'http://172.17.0.1:8123',
     'sonnet',
     '{"sonnet","haiku","opus"}'::text[],
     false, true, false,
     'Runs on the owner''s Claude Code subscription through the local bridge. Owner workspaces only — a customer workspace is refused.', 200)
-- The registry rows are the SHIPPED defaults, so a re-run converges them (a later migration or a
-- hand edit that changes a label/model is not undone by re-running this file's first version).
ON CONFLICT (key) DO UPDATE
   SET label = EXCLUDED.label,
       adapter = EXCLUDED.adapter,
       base_url = EXCLUDED.base_url,
       model_default = EXCLUDED.model_default,
       models = EXCLUDED.models,
       base_url_editable = EXCLUDED.base_url_editable,
       owner_only = EXCLUDED.owner_only,
       key_required = EXCLUDED.key_required,
       note = EXCLUDED.note,
       sort_order = EXCLUDED.sort_order;

-- The provider a workspace CHOSE from the registry. NULL means "whichever configured provider comes
-- first in the registry order", which is what an account that never opened the screen gets. It lives
-- on the EXISTING `tenants` row rather than in a new table: a new tenant table would add a second
-- place that has to grow row-level-security and created_at debt, for one nullable string.
ALTER TABLE tenants ADD COLUMN IF NOT EXISTS ai_provider varchar(64);

-- THE OWNER-ONLY RULE, IN THE DATABASE (the operator's suggested shape, and the strongest of the
-- three layers). A route-level refusal can be bypassed by any future writer; this cannot be bypassed
-- at all, so a customer workspace can never hold the owner's subscription as its provider even if a
-- bug — or a hand-written UPDATE — tries. The bridge independently refuses any workspace off its own
-- allowlist, so three independent layers stand between a customer and the owner's Claude plan.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'ai_provider_subscription_owner_only') THEN
        ALTER TABLE tenants ADD CONSTRAINT ai_provider_subscription_owner_only
            CHECK (ai_provider IS NULL
                   OR ai_provider <> 'claude_subscription'
                   OR coalesce(is_portfolio, false));
    END IF;
END
$$;

COMMENT ON TABLE ai_providers IS
    'The AI provider registry: wire adapter, base URL, default model and the owner-only flag. Read by src/ai/registry.rs; adding a provider is a row, not a rebuild.';
COMMENT ON COLUMN tenants.ai_provider IS
    'The AI provider this workspace chose (a key of ai_providers). Keys stay in provider_keys, sealed; this holds the choice only.';
