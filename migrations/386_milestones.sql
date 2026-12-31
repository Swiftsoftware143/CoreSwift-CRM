-- Audit gap 12.8, as changed by David on 2026-12-31: milestone playbooks. No birthdays anywhere.

-- WHEN A RULE WAS TURNED ON. A milestone rule only acts on events after this moment, whichever door
-- switched it on (console, API, MCP), so the database stamps it.
ALTER TABLE public.automation_rules ADD COLUMN IF NOT EXISTS activated_at timestamptz;
CREATE OR REPLACE FUNCTION public.automation_rules_stamp_activated() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.is_active IS NOT FALSE AND (TG_OP = 'INSERT' OR OLD.is_active IS FALSE) THEN
        NEW.activated_at := now();
    END IF;
    RETURN NEW;
END $$;
DROP TRIGGER IF EXISTS trg_automation_rules_activated ON public.automation_rules;
CREATE TRIGGER trg_automation_rules_activated BEFORE INSERT OR UPDATE OF is_active ON public.automation_rules
    FOR EACH ROW EXECUTE FUNCTION public.automation_rules_stamp_activated();

CREATE TABLE IF NOT EXISTS public.milestone_settings (
    tenant_id          uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    sending_enabled    boolean NOT NULL DEFAULT false,  -- messages to contacts
    auto_close_enabled boolean NOT NULL DEFAULT false,  -- closing dead deals
    daily_enroll_limit integer NOT NULL DEFAULT 25 CHECK (daily_enroll_limit BETWEEN 1 AND 1000),
    fields             jsonb NOT NULL DEFAULT '{}'::jsonb,  -- the account's own wording for [fields]
    topics             text[] NOT NULL DEFAULT '{}',        -- what people can choose to hear about
    updated_at         timestamptz NOT NULL DEFAULT now(),
    updated_by         uuid
);
ALTER TABLE public.milestone_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.milestone_settings FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.milestone_settings;
CREATE POLICY tenant_isolation ON public.milestone_settings
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- One row per event a rule reacted to. The unique key is what makes every trigger fire once.
CREATE TABLE IF NOT EXISTS public.milestone_runs (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    rule_id        uuid NOT NULL REFERENCES public.automation_rules(id) ON DELETE CASCADE,
    contact_id     uuid REFERENCES public.contacts(id) ON DELETE CASCADE,
    opportunity_id uuid REFERENCES public.opportunities(id) ON DELETE CASCADE,
    ticket_id      uuid REFERENCES public.tickets(id) ON DELETE CASCADE,
    event          text NOT NULL,
    event_key      text NOT NULL,
    context        jsonb NOT NULL DEFAULT '{}'::jsonb,
    status         text NOT NULL DEFAULT 'running' CHECK (status IN ('running', 'stopped', 'finished')),
    stop_reason    text,
    started_at     timestamptz NOT NULL DEFAULT now(),
    ended_at       timestamptz,
    UNIQUE (rule_id, event_key)
);
CREATE INDEX IF NOT EXISTS idx_milestone_runs_contact ON public.milestone_runs (tenant_id, contact_id, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_milestone_runs_tenant_day ON public.milestone_runs (tenant_id, started_at);
ALTER TABLE public.milestone_runs ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.milestone_runs FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.milestone_runs;
CREATE POLICY tenant_isolation ON public.milestone_runs
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- What CoreSwift cannot know by itself: orders, usage, sign-ins, contract dates, setup finished.
-- Other apps post these to /api/v1/milestones/signals.
CREATE TABLE IF NOT EXISTS public.contact_signals (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id   uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    kind         text NOT NULL CHECK (kind IN ('order', 'usage', 'login', 'contract', 'setup_finished', 'refund', 'cancelled')),
    name         text NOT NULL DEFAULT '',
    value        double precision,
    data         jsonb NOT NULL DEFAULT '{}'::jsonb,
    occurred_at  timestamptz NOT NULL DEFAULT now(),
    external_ref text,
    created_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_contact_signals_contact ON public.contact_signals (tenant_id, contact_id, kind, occurred_at DESC);
CREATE INDEX IF NOT EXISTS idx_contact_signals_kind ON public.contact_signals (tenant_id, kind, occurred_at DESC);
CREATE UNIQUE INDEX IF NOT EXISTS uq_contact_signals_ref ON public.contact_signals (tenant_id, kind, external_ref) WHERE external_ref IS NOT NULL;
ALTER TABLE public.contact_signals ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.contact_signals FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.contact_signals;
CREATE POLICY tenant_isolation ON public.contact_signals
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.contact_message_preferences (
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id         uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    topics             text[] NOT NULL DEFAULT '{}',   -- empty = has not chosen, so everything
    marketing_email    boolean NOT NULL DEFAULT true,
    marketing_text     boolean NOT NULL DEFAULT true,
    reorder_every_days integer CHECK (reorder_every_days IS NULL OR reorder_every_days BETWEEN 1 AND 3650),
    stopped_reason     text,
    kept_at            timestamptz,
    changed_at         timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, contact_id)
);
ALTER TABLE public.contact_message_preferences ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.contact_message_preferences FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.contact_message_preferences;
CREATE POLICY tenant_isolation ON public.contact_message_preferences
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- tickets.csat_score has existed, unused, since the helpdesk was built. The rating goes there.
ALTER TABLE public.tickets ADD COLUMN IF NOT EXISTS csat_comment text;
ALTER TABLE public.tickets ADD COLUMN IF NOT EXISTS csat_rated_at timestamptz;
