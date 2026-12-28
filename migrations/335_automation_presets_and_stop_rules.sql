-- 335: Automation presets and stop rules (kanban t_1f2acf89)
--
-- The 12 user-facing automation types are MASTER PRESETS (global, edited only by the SwiftSoftware
-- platform admin, seeded by src/automation/presets.rs). A rule stores a SNAPSHOT of the preset it
-- was created from, so a later master edit can never move an automation that already exists.
-- `automation_stops` is the stop ledger: every reply / booking / purchase / opt-out / stage stop
-- writes one row, and the send path re-checks it immediately before each send.

CREATE TABLE IF NOT EXISTS public.automation_presets (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    preset_key          text NOT NULL UNIQUE,
    name                text NOT NULL,
    grp                 text NOT NULL CHECK (grp IN ('sales', 'service', 'ongoing')),
    starts_when         jsonb NOT NULL DEFAULT '{}'::jsonb,
    send_schedule_text  text NOT NULL DEFAULT '',
    steps               jsonb NOT NULL DEFAULT '[]'::jsonb,
    stop_rules          jsonb NOT NULL DEFAULT '[]'::jsonb,
    counts_toward_cap   boolean NOT NULL DEFAULT true,
    sending_hours       jsonb NOT NULL DEFAULT '{"start":"09:00","end":"20:00","tz":"contact"}'::jsonb,
    starter_messages    jsonb NOT NULL DEFAULT '[]'::jsonb,
    legal_required      boolean NOT NULL DEFAULT false,
    is_custom           boolean NOT NULL DEFAULT false,
    sort_order          integer NOT NULL DEFAULT 0,
    updated_at          timestamptz NOT NULL DEFAULT now(),
    updated_by          uuid
);

CREATE TABLE IF NOT EXISTS public.tenant_automation_presets (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    name        text NOT NULL,
    based_on    text NOT NULL,
    settings    jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_by  uuid,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, name)
);

ALTER TABLE public.tenant_automation_presets ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.tenant_automation_presets FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.tenant_automation_presets;
CREATE POLICY tenant_isolation ON public.tenant_automation_presets
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.automation_rules ADD COLUMN IF NOT EXISTS automation_type text;
ALTER TABLE public.automation_rules ADD COLUMN IF NOT EXISTS automation_group text;
ALTER TABLE public.automation_rules ADD COLUMN IF NOT EXISTS counts_toward_cap boolean NOT NULL DEFAULT true;
ALTER TABLE public.automation_rules ADD COLUMN IF NOT EXISTS sending_hours jsonb;
ALTER TABLE public.automation_rules ADD COLUMN IF NOT EXISTS preset_snapshot jsonb;
ALTER TABLE public.automation_rules ADD COLUMN IF NOT EXISTS stop_rules jsonb;

CREATE TABLE IF NOT EXISTS public.automation_stops (
    seq         bigserial PRIMARY KEY,
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id  uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    scope       text NOT NULL CHECK (scope IN ('sales', 'channel', 'rule', 'all')),
    reason      text NOT NULL,
    source      text NOT NULL,
    channel     text,
    rule_id     uuid,
    detail      jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_automation_stops_contact
    ON public.automation_stops (tenant_id, contact_id, seq DESC);

ALTER TABLE public.automation_stops ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.automation_stops FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.automation_stops;
CREATE POLICY tenant_isolation ON public.automation_stops
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.automation_entries ADD COLUMN IF NOT EXISTS exit_reason text;

CREATE INDEX IF NOT EXISTS idx_automation_rules_tenant_type
    ON public.automation_rules (tenant_id, automation_type);

-- Stage actions: "Stop an automation" (a chosen rule) and "Stop all sales follow-up".
ALTER TABLE public.deal_stage_automations
    ADD COLUMN IF NOT EXISTS automation_rule_id uuid REFERENCES public.automation_rules(id) ON DELETE SET NULL;
ALTER TABLE public.deal_stage_automations DROP CONSTRAINT IF EXISTS deal_stage_automations_kind;
ALTER TABLE public.deal_stage_automations ADD CONSTRAINT deal_stage_automations_kind CHECK (
    action_kind IN ('tag', 'workflow', 'stop_automation', 'stop_sales_followup')
    AND (action_kind <> 'tag' OR tag_id IS NOT NULL)
    AND (action_kind <> 'stop_automation' OR automation_rule_id IS NOT NULL)
);
