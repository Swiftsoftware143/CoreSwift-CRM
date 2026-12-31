-- 384_milestone_playbooks.sql — MILESTONE PLAYBOOKS (coreswift-playbooks v1).
--
-- WHAT THIS ADDS (all additive; every statement guarded so a re-run is a no-op):
--   a. The library can now carry the v1 format BESIDE the v5 catalogue: `format`, `settings` and
--      `starts` on `library_playbooks` (defaults keep every v5 row exactly as it was).
--   b. The shared v1 vocabulary: `library_automation_types` (7 new automation types with their
--      group, cap flag and sending:false), `library_fields` (43 field names) and `library_rules`
--      (the 10 rules).
--   c. Per-account sending switch: `library_sending` — OFF by default, so a v1 playbook installs and
--      turns on as DRAFTS and nothing goes to a customer until the account turns sending on. Also
--      holds the editable daily enrolment cap for time-based triggers (25 a day).
--   d. `email_campaign_steps`: `condition_key` (a message's condition), `delay_minutes` (the v1
--      trigger-relative delay, negative = before the date), `audience` (contact / owner / manager /
--      system) and `step_key` (the message's own id).
--   e. `automation_presets.sending_default` — false for the 7 new types (a rule made from them
--      starts OFF; alerts by email or text count as sending).
--
-- No destructive statement in this file.

ALTER TABLE public.library_playbooks ADD COLUMN IF NOT EXISTS format text NOT NULL DEFAULT 'v5';
ALTER TABLE public.library_playbooks ADD COLUMN IF NOT EXISTS settings jsonb NOT NULL DEFAULT '{}'::jsonb;
ALTER TABLE public.library_playbooks ADD COLUMN IF NOT EXISTS starts text NOT NULL DEFAULT '';

CREATE TABLE IF NOT EXISTS public.library_automation_types (
    preset_key        text PRIMARY KEY,
    name              text NOT NULL,
    is_new            boolean NOT NULL DEFAULT false,
    starts            text NOT NULL DEFAULT '',
    sends             text NOT NULL DEFAULT '',
    stops             text NOT NULL DEFAULT '',
    cap               text NOT NULL DEFAULT '',
    counts_toward_cap boolean NOT NULL DEFAULT true,
    automation_group  text NOT NULL DEFAULT 'ongoing',
    sending           boolean NOT NULL DEFAULT false,
    position          integer NOT NULL DEFAULT 0,
    format            text NOT NULL DEFAULT 'v1',
    version           integer NOT NULL DEFAULT 1,
    updated_at        timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.library_fields (
    name       text PRIMARY KEY,
    position   integer NOT NULL DEFAULT 0,
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.library_rules (
    position   integer PRIMARY KEY,
    body       text NOT NULL,
    format     text NOT NULL DEFAULT 'v1',
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS public.library_sending (
    tenant_id        uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    sending_on       boolean NOT NULL DEFAULT false,
    daily_enroll_cap integer NOT NULL DEFAULT 25,
    updated_by       uuid,
    updated_at       timestamptz NOT NULL DEFAULT now()
);

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'library_sending_daily_cap_check') THEN
        ALTER TABLE public.library_sending
            ADD CONSTRAINT library_sending_daily_cap_check
            CHECK (daily_enroll_cap >= 1 AND daily_enroll_cap <= 5000);
    END IF;
END $$;

ALTER TABLE public.library_sending ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.library_sending FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.library_sending;
CREATE POLICY tenant_isolation ON public.library_sending
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.email_campaign_steps ADD COLUMN IF NOT EXISTS condition_key text;
ALTER TABLE public.email_campaign_steps ADD COLUMN IF NOT EXISTS delay_minutes integer;
ALTER TABLE public.email_campaign_steps ADD COLUMN IF NOT EXISTS audience text NOT NULL DEFAULT 'contact';
ALTER TABLE public.email_campaign_steps ADD COLUMN IF NOT EXISTS step_key text;

ALTER TABLE public.automation_presets ADD COLUMN IF NOT EXISTS sending_default boolean NOT NULL DEFAULT true;
