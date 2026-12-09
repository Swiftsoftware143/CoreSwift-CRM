-- Template library, playbook store and the canonical event inbox (kanban t_cf475ea4).
--
-- WHY THIS EXISTS
--   The product shipped campaigns and automations, but it had no LIBRARY: every workspace started
--   from a blank New Campaign form, the 27 lifecycle sequences the product knows how to write were
--   knowledge in an operator's head, and there was no place to keep a versioned playbook (goal,
--   audience, node graph, mandatory stops, variants, learnings). There was also no ONE event
--   vocabulary: a snippet, a native integration and a server-side call each had their own path, so
--   "what happened to this person" could not be answered.
--
--   Everything here is EXPAND only: new tables, plus nullable columns on email_campaigns and tenants.
--   No row is rewritten, nothing is deleted, and the seeded templates are DRAFTS - an install is the
--   only thing that creates a campaign, and an install never activates it.
--
-- PLAN CAPACITY
--   Capacity is an entitlement too (David, 2026-12-08): sequence count, installed packs. ONE row per
--   plan, so the limit is data an operator can read instead of a constant buried in a handler.
--   Paused and archived rows are NOT counted by the reader in `templates::gate`.
CREATE TABLE IF NOT EXISTS plan_capacity (
    plan_slug      TEXT PRIMARY KEY,
    max_sequences  INTEGER NOT NULL DEFAULT 0,
    max_playbooks  INTEGER NOT NULL DEFAULT 0,
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

INSERT INTO plan_capacity (plan_slug, max_sequences, max_playbooks) VALUES
    ('free',         8,   2),
    ('inbox',        0,   0),
    ('starter',      20,  5),
    ('pro',          35, 10),
    ('professional', 35, 10),
    ('enterprise',  100, 25),
    ('agency',      100, 25)
ON CONFLICT (plan_slug) DO NOTHING;

-- Categories are ROWS, not a hard-coded enum (spec A): an operator renames "Local Directory" to
-- "Trades" and every template in it moves with the row. Seeded per workspace by the template seeder.
CREATE TABLE IF NOT EXISTS template_categories (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    position    INTEGER NOT NULL DEFAULT 0,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_template_categories_tenant_name
    ON template_categories (tenant_id, lower(name));
CREATE INDEX IF NOT EXISTS idx_template_categories_tenant
    ON template_categories (tenant_id, position);

-- One row per template per workspace. `code` is STABLE (MKT-01 ...); the name, category and steps
-- are editable and a code never changes when a copy is rewritten.
CREATE TABLE IF NOT EXISTS campaign_templates (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id             UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    code                  TEXT NOT NULL,
    name                  TEXT NOT NULL,
    category_id           UUID REFERENCES template_categories(id) ON DELETE SET NULL,
    description           TEXT NOT NULL DEFAULT '',
    goal                  TEXT NOT NULL DEFAULT '',
    audience_rule         JSONB NOT NULL DEFAULT '{}'::jsonb,
    steps                 JSONB NOT NULL DEFAULT '[]'::jsonb,
    stop_conditions       JSONB NOT NULL DEFAULT '[]'::jsonb,
    variants              JSONB NOT NULL DEFAULT '[]'::jsonb,
    learnings             JSONB NOT NULL DEFAULT '[]'::jsonb,
    min_plan              TEXT NOT NULL DEFAULT 'free',
    min_plan_rank         INTEGER NOT NULL DEFAULT 0,
    trigger_event         TEXT,
    status                TEXT NOT NULL DEFAULT 'draft'
        CHECK (status IN ('draft', 'installed', 'archived')),
    installed_campaign_id UUID REFERENCES email_campaigns(id) ON DELETE SET NULL,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_campaign_templates_tenant_code
    ON campaign_templates (tenant_id, code);
CREATE INDEX IF NOT EXISTS idx_campaign_templates_tenant
    ON campaign_templates (tenant_id, status);

-- A playbook is the VERSIONED definition (spec B). The current version lives on the parent row so a
-- reader never has to guess, and every save appends an immutable version — editing never rewrites
-- the bytes a previous run used.
CREATE TABLE IF NOT EXISTS playbooks (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    template_code   TEXT,
    current_version INTEGER NOT NULL DEFAULT 1,
    created_by      UUID,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_playbooks_tenant_name
    ON playbooks (tenant_id, lower(name));

CREATE TABLE IF NOT EXISTS playbook_versions (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    playbook_id UUID NOT NULL REFERENCES playbooks(id) ON DELETE CASCADE,
    version     INTEGER NOT NULL,
    definition  JSONB NOT NULL,
    created_by  UUID,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (playbook_id, version)
);

-- The ONE canonical event every door writes (spec C). `door` names which door, so the inbox can
-- prove all three are real; an idempotency key makes a replayed server-side call write nothing.
CREATE TABLE IF NOT EXISTS sequence_events (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    event_name      TEXT NOT NULL,
    contact_id      UUID REFERENCES contacts(id) ON DELETE SET NULL,
    email           TEXT,
    door            TEXT NOT NULL CHECK (door IN ('snippet', 'native', 'server', 'console')),
    provider        TEXT,
    idempotency_key TEXT,
    payload         JSONB NOT NULL DEFAULT '{}'::jsonb,
    occurred_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    received_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    handled         TEXT NOT NULL DEFAULT 'recorded'
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_sequence_events_idempotency
    ON sequence_events (tenant_id, door, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_sequence_events_recent
    ON sequence_events (tenant_id, received_at DESC);
CREATE INDEX IF NOT EXISTS idx_sequence_events_name
    ON sequence_events (tenant_id, event_name, received_at DESC);

-- A sequence can start from a canonical EVENT, not only from a tag (spec D/E proof): the event
-- inbox enrols the person into every active campaign whose trigger_event matches.
ALTER TABLE email_campaigns ADD COLUMN IF NOT EXISTS trigger_event TEXT;
-- The template a campaign was installed from, so the library can say "installed" and never install
-- the same pack twice by accident.
ALTER TABLE email_campaigns ADD COLUMN IF NOT EXISTS template_code TEXT;
-- The playbook definition a campaign was built from (nullable: hand-built campaigns have none).
ALTER TABLE email_campaigns ADD COLUMN IF NOT EXISTS playbook_id UUID;

-- The public token the snippet and the native integration door present. Minted for every existing
-- workspace here; the sign-up mint adds it for new ones. A token is not a password: it can only
-- WRITE an event into the workspace it names, never read one.
ALTER TABLE tenants ADD COLUMN IF NOT EXISTS event_ingest_token TEXT;
UPDATE tenants
   SET event_ingest_token = md5(id::text || clock_timestamp()::text)
 WHERE event_ingest_token IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_tenants_event_ingest_token
    ON tenants (event_ingest_token)
    WHERE event_ingest_token IS NOT NULL;
