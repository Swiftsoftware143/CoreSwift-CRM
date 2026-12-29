-- 344: Message cap (kanban t_3381e438)
--
-- Every automated message an account sends to ONE person (automations whose type is marked
-- "Counts" in Card 1, plus campaigns) is counted per CONTACT ACROSS ALL CHANNELS:
--   * message_cap_settings   — the account's four numbers (2 in 24 hours, 5 in 7 days,
--                              1 marketing text in 24 hours, 3 in 7 days by default). No row = the
--                              starting values.
--   * contact_message_log    — THE count. One row per counted message admitted to a contact
--                              (channel email/sms, source automation/campaign/missedcallrespondr).
--                              The admit runs under a per-contact advisory lock, so two automations
--                              sending at the same moment cannot both slip under the cap.
--   * message_cap_held       — a message over the cap WAITS here (priority, then oldest first),
--                              is re-checked for stop rules and consent before it goes, is skipped
--                              after 7 days, and is dropped the moment the contact replies.
--   * automation_rules.priority — High / Normal / Low on each automation (default Normal).
--
-- Reversible: DROP TABLE message_cap_held, contact_message_log, message_cap_settings;
--             ALTER TABLE automation_rules DROP COLUMN priority; DELETE FROM _sqlx_migrations
--             WHERE version = 344;

CREATE TABLE IF NOT EXISTS public.message_cap_settings (
    tenant_id     uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    daily_max     integer NOT NULL DEFAULT 2 CHECK (daily_max >= 0),
    weekly_max    integer NOT NULL DEFAULT 5 CHECK (weekly_max >= 0),
    sms_daily_max integer NOT NULL DEFAULT 1 CHECK (sms_daily_max >= 0),
    sms_weekly_max integer NOT NULL DEFAULT 3 CHECK (sms_weekly_max >= 0),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    updated_by    uuid
);

ALTER TABLE public.message_cap_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.message_cap_settings FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.message_cap_settings;
CREATE POLICY tenant_isolation ON public.message_cap_settings
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.contact_message_log (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id  uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    channel     text NOT NULL CHECK (channel IN ('email', 'sms')),
    source      text NOT NULL DEFAULT 'automation',
    rule_id     uuid,
    campaign_id uuid,
    priority    text NOT NULL DEFAULT 'normal',
    sent_at     timestamptz NOT NULL DEFAULT now(),
    detail      jsonb NOT NULL DEFAULT '{}'::jsonb
);
CREATE INDEX IF NOT EXISTS idx_contact_message_log_contact
    ON public.contact_message_log (tenant_id, contact_id, sent_at DESC);

ALTER TABLE public.contact_message_log ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.contact_message_log FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.contact_message_log;
CREATE POLICY tenant_isolation ON public.contact_message_log
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.message_cap_held (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id    uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    channel       text NOT NULL CHECK (channel IN ('email', 'sms')),
    source        text NOT NULL DEFAULT 'automation' CHECK (source IN ('automation', 'campaign')),
    rule_id       uuid,
    campaign_id   uuid,
    enrolment_id  uuid,
    step_order    integer,
    automation_name text,
    automation_type text,
    priority      text NOT NULL DEFAULT 'normal' CHECK (priority IN ('high', 'normal', 'low')),
    action_type   text,
    action_config jsonb NOT NULL DEFAULT '{}'::jsonb,
    entity_type   text,
    entity_id     uuid,
    stop_seq      bigint NOT NULL DEFAULT 0,
    status        text NOT NULL DEFAULT 'held'
                  CHECK (status IN ('held', 'sent', 'skipped', 'dropped', 'failed')),
    reason        text,
    held_at       timestamptz NOT NULL DEFAULT now(),
    expires_at    timestamptz NOT NULL DEFAULT now() + interval '7 days',
    released_at   timestamptz,
    resolved_at   timestamptz
);
CREATE INDEX IF NOT EXISTS idx_message_cap_held_contact
    ON public.message_cap_held (tenant_id, contact_id, status);
CREATE INDEX IF NOT EXISTS idx_message_cap_held_open
    ON public.message_cap_held (tenant_id, status, held_at) WHERE status = 'held';
-- ONE open held row per campaign step: a parked step retried every tick must not queue twice.
CREATE UNIQUE INDEX IF NOT EXISTS uq_message_cap_held_campaign_step
    ON public.message_cap_held (enrolment_id, step_order)
    WHERE status = 'held' AND source = 'campaign';

ALTER TABLE public.message_cap_held ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.message_cap_held FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.message_cap_held;
CREATE POLICY tenant_isolation ON public.message_cap_held
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.automation_rules
    ADD COLUMN IF NOT EXISTS priority text NOT NULL DEFAULT 'normal';

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'automation_rules_priority_check'
           AND conrelid = 'public.automation_rules'::regclass
    ) THEN
        ALTER TABLE public.automation_rules
            ADD CONSTRAINT automation_rules_priority_check
            CHECK (priority IN ('high', 'normal', 'low'));
    END IF;
END $$;
