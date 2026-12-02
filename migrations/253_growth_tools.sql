-- 253_growth_tools.sql — the thirteen growth tools David asked for (kanban t_95b5125d)
--
-- Additive only. Every table is new; the ONE change to an existing table is the `tasks.source`
-- check, which today accepts only 'manual' and 'score_threshold' — an automation action and a
-- recurring template both write a task, so the constraint has to name those sources or the INSERT
-- 500s at run time while every compile is green.
--
-- Nothing here backfills, deletes or rewrites a customer row.

-- ── 1. a task can be raised by an automation or a recurring template ───────────────────────────
ALTER TABLE tasks DROP CONSTRAINT IF EXISTS tasks_source_check;
ALTER TABLE tasks
    ADD CONSTRAINT tasks_source_check
    CHECK (source = ANY (ARRAY['manual'::text, 'score_threshold'::text, 'automation'::text, 'template'::text]));

-- ── 3. keyword reply triggers: a word in the reply applies a tag / moves the stage / returns copy ──
CREATE TABLE IF NOT EXISTS keyword_triggers (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL,
    keyword       text NOT NULL,
    tag_id        uuid,
    stage_id      uuid,
    reply_subject text,
    reply_body    text,
    is_active     boolean NOT NULL DEFAULT true,
    times_fired   integer NOT NULL DEFAULT 0,
    last_fired_at timestamptz,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, keyword)
);

-- ── 4. enrichment: what was filled, from where, and what was deliberately left alone ───────────
CREATE TABLE IF NOT EXISTS contact_enrichment (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL,
    contact_id    uuid NOT NULL,
    domain        text,
    website       text,
    industry      text,
    size          text,
    source        text NOT NULL,
    filled        jsonb NOT NULL DEFAULT '[]'::jsonb,
    kept          jsonb NOT NULL DEFAULT '[]'::jsonb,
    created_at    timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, contact_id)
);

-- ── 5. AI fit scoring: one row per computation, with the reason a person can read ──────────────
CREATE TABLE IF NOT EXISTS fit_scores (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  uuid NOT NULL,
    contact_id uuid NOT NULL,
    points     integer NOT NULL,
    reason     text NOT NULL,
    signals    jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- ── 6. AI-drafted outreach: a draft a person approves before anything is queued ────────────────
CREATE TABLE IF NOT EXISTS outreach_drafts (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id          uuid NOT NULL,
    contact_id         uuid NOT NULL,
    kind               text NOT NULL CHECK (kind IN ('first_touch', 'onboarding')),
    step               integer NOT NULL DEFAULT 1,
    subject            text NOT NULL,
    body               text NOT NULL,
    status             text NOT NULL DEFAULT 'draft'
                       CHECK (status IN ('draft', 'approved', 'queued', 'discarded')),
    approved_by        uuid,
    approved_at        timestamptz,
    queued_message_id  uuid,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now()
);

-- ── 7. the Q1–Q8 prequalification form and its answers ────────────────────────────────────────
CREATE TABLE IF NOT EXISTS prequal_forms (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL,
    slug        text NOT NULL,
    title       text NOT NULL,
    questions   jsonb NOT NULL,
    answer_map  jsonb NOT NULL DEFAULT '[]'::jsonb,
    pipeline_id uuid,
    stage_id    uuid,
    is_active   boolean NOT NULL DEFAULT true,
    submissions integer NOT NULL DEFAULT 0,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, slug)
);
-- The public form is looked up by slug alone, so two workspaces cannot share one address.
CREATE UNIQUE INDEX IF NOT EXISTS prequal_forms_slug_public
    ON prequal_forms (lower(slug));

CREATE TABLE IF NOT EXISTS prequal_submissions (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id      uuid NOT NULL,
    form_id        uuid NOT NULL,
    contact_id     uuid,
    opportunity_id uuid,
    email          text,
    name           text,
    answers        jsonb NOT NULL DEFAULT '{}'::jsonb,
    tags_applied   jsonb NOT NULL DEFAULT '[]'::jsonb,
    created_at     timestamptz NOT NULL DEFAULT now()
);

-- ── 8. per-tag sync toggles (which tags push to a capture app, not one whole-list switch) ──────
CREATE TABLE IF NOT EXISTS tag_sync_toggles (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  uuid NOT NULL,
    app        text NOT NULL,
    tag_name   text NOT NULL,
    enabled    boolean NOT NULL DEFAULT true,
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, app, tag_name)
);

-- ── 9. city tagging: the switch, per workspace ────────────────────────────────────────────────
CREATE TABLE IF NOT EXISTS growth_settings (
    tenant_id          uuid PRIMARY KEY,
    enrichment_enabled boolean NOT NULL DEFAULT true,
    city_tags_enabled  boolean NOT NULL DEFAULT true,
    attribution_enabled boolean NOT NULL DEFAULT true,
    city_tag_prefix    text NOT NULL DEFAULT '',
    updated_at         timestamptz NOT NULL DEFAULT now()
);

-- ── 10. lead-source attribution: the campaign/click that produced the lead ────────────────────
CREATE TABLE IF NOT EXISTS contact_attribution (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid NOT NULL,
    contact_id   uuid NOT NULL,
    utm_source   text,
    utm_medium   text,
    utm_campaign text,
    utm_term     text,
    utm_content  text,
    landing_url  text,
    referrer     text,
    click_id     text,
    captured_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, contact_id)
);

-- ── 11. recurring task templates ──────────────────────────────────────────────────────────────
CREATE TABLE IF NOT EXISTS task_templates (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL,
    name        text NOT NULL,
    cadence     text NOT NULL CHECK (cadence IN ('daily', 'weekly', 'monthly')),
    items       jsonb NOT NULL DEFAULT '[]'::jsonb,
    assignee_id uuid,
    next_run_on date NOT NULL,
    is_active   boolean NOT NULL DEFAULT true,
    last_run_at timestamptz,
    runs        integer NOT NULL DEFAULT 0,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);

-- ── 13. the client monthly report, and the link that shares it ────────────────────────────────
CREATE TABLE IF NOT EXISTS client_report_shares (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  uuid NOT NULL,
    client_id  uuid NOT NULL,
    month      text NOT NULL,
    token      text NOT NULL UNIQUE,
    payload    jsonb NOT NULL,
    revoked    boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, client_id, month)
);
