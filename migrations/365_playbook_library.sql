-- 365_playbook_library.sql — THE PLAYBOOK LIBRARY v5 (kanban t_0a9c4d69, Card 18).
--
-- WHAT THIS ADDS (all additive; every statement guarded so a re-run is a no-op):
--   a. the SHARED catalogue (owned by the SwiftSoftware admin, read by every account):
--      `library_categories`, `library_playbooks`, `library_packs` — seeded from the built-in v5
--      catalog on boot. `version` + `content_hash` are what let an update be PREVIEWED and
--      ACCEPTED per account instead of pushed silently.
--   b. `library_release_gates` — a gate row the owner confirms (who + when). The Law office,
--      Dental and medical and Pharmacy packs stay hidden until `legal_privacy_review` is recorded.
--   c. per-account state, every table tenant-scoped with forced RLS:
--      `library_answers` (the four answers saved once per account), `library_installs` (one row per
--      account per playbook — the unique index is what makes a second install add nothing),
--      `library_pack_installs` (one row per account per pack), `library_check_confirmations`
--      (a Check-first note confirmed with who + when; an unconfirmed note blocks turning on).
--   d. `email_campaign_steps.guard_issue` — the content-guard refusal written by the campaign
--      runner (wire-fraud / private-details) beside the existing `link_issue` flag.
--
-- No destructive statement in this file.

CREATE TABLE IF NOT EXISTS public.library_categories (
    name         text PRIMARY KEY,
    position     integer NOT NULL DEFAULT 0,
    industries   jsonb NOT NULL DEFAULT '[]'::jsonb,
    hide_general jsonb NOT NULL DEFAULT '[]'::jsonb,
    updated_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.library_playbooks (
    code          text PRIMARY KEY,
    name          text NOT NULL,
    industry      text NOT NULL,
    category      text NOT NULL,
    goal          text NOT NULL,
    about         text NOT NULL,
    pipeline      text NOT NULL,
    presets       text NOT NULL,
    stops         text NOT NULL,
    report        text NOT NULL,
    check_note    text,
    messages      jsonb NOT NULL DEFAULT '[]'::jsonb,
    content_hash  text NOT NULL,
    version       integer NOT NULL DEFAULT 1,
    min_plan_rank integer NOT NULL DEFAULT 1,
    updated_at    timestamptz NOT NULL DEFAULT now(),
    updated_by    uuid
);

CREATE TABLE IF NOT EXISTS public.library_packs (
    code         text PRIMARY KEY,
    name         text NOT NULL,
    industry     text NOT NULL,
    about        text NOT NULL DEFAULT '',
    trade        boolean NOT NULL DEFAULT false,
    hidden_gate  text,
    min_plan_rank integer NOT NULL DEFAULT 1,
    includes     jsonb NOT NULL DEFAULT '[]'::jsonb,
    content_hash text NOT NULL,
    version      integer NOT NULL DEFAULT 1,
    updated_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.library_release_gates (
    gate         text PRIMARY KEY,
    description  text NOT NULL DEFAULT '',
    confirmed_by text,
    confirmed_at timestamptz
);

INSERT INTO public.library_release_gates (gate, description)
VALUES ('legal_privacy_review',
        'The owner confirms the legal and privacy review for the Law office, Dental and medical and Pharmacy packs.')
ON CONFLICT (gate) DO NOTHING;

CREATE TABLE IF NOT EXISTS public.library_answers (
    tenant_id  uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    business   text NOT NULL DEFAULT '',
    service    text NOT NULL DEFAULT '',
    link       text NOT NULL DEFAULT '',
    sender     text NOT NULL DEFAULT '',
    industry   text NOT NULL DEFAULT '',
    updated_by uuid,
    updated_at timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE public.library_answers ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.library_answers FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.library_answers;
CREATE POLICY tenant_isolation ON public.library_answers
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.library_installs (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id         uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    playbook_code     text NOT NULL,
    playbook_version  integer NOT NULL DEFAULT 1,
    pack_code         text,
    source            text NOT NULL DEFAULT 'own',
    placed_by_admin   boolean NOT NULL DEFAULT false,
    installed_by      uuid,
    pipeline_id       uuid,
    campaign_id       uuid,
    item_ids          jsonb NOT NULL DEFAULT '{}'::jsonb,
    origin            jsonb NOT NULL DEFAULT '{}'::jsonb,
    summary           jsonb NOT NULL DEFAULT '{}'::jsonb,
    activated_at      timestamptz,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE public.library_installs ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.library_installs FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.library_installs;
CREATE POLICY tenant_isolation ON public.library_installs
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ONE install per account per playbook: a second install adds nothing.
CREATE UNIQUE INDEX IF NOT EXISTS uq_library_installs_tenant_playbook
    ON public.library_installs (tenant_id, playbook_code);
CREATE INDEX IF NOT EXISTS idx_library_installs_campaign
    ON public.library_installs (tenant_id, campaign_id);

CREATE TABLE IF NOT EXISTS public.library_pack_installs (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    pack_code       text NOT NULL,
    pack_version    integer NOT NULL DEFAULT 1,
    source          text NOT NULL DEFAULT 'own',
    placed_by_admin boolean NOT NULL DEFAULT false,
    installed_by    uuid,
    summary         jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at      timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE public.library_pack_installs ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.library_pack_installs FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.library_pack_installs;
CREATE POLICY tenant_isolation ON public.library_pack_installs
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE UNIQUE INDEX IF NOT EXISTS uq_library_pack_installs_tenant_pack
    ON public.library_pack_installs (tenant_id, pack_code);

CREATE TABLE IF NOT EXISTS public.library_check_confirmations (
    tenant_id         uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    playbook_code     text NOT NULL,
    confirmed_by_name text NOT NULL,
    confirmed_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, playbook_code)
);

ALTER TABLE public.library_check_confirmations ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.library_check_confirmations FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.library_check_confirmations;
CREATE POLICY tenant_isolation ON public.library_check_confirmations
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.email_campaign_steps ADD COLUMN IF NOT EXISTS guard_issue text;

COMMENT ON COLUMN public.email_campaign_steps.guard_issue IS
    'Set by the campaign runner when a content guard refuses the step (wiring/bank instructions, or private health/case details). A flagged step is never sent and its campaign is paused (kanban t_0a9c4d69).';
