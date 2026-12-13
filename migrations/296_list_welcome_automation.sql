-- 296 — EVERY LIST CARRIES ITS WELCOME AUTOMATION (David, 2026-12-11).
--
-- "In each list you should have an automation set up - welcome email is always going to be 60
-- seconds after the person gets on the list. Even with the affiliate list I can always go in and
-- change things."
--
-- A list without a welcome automation is an INCOMPLETE list, so this migration gives every list
-- that already exists the two channels (email ON, SMS OFF, both 60 seconds) and the create door
-- mints them in the same transaction for every list made from now on (src/lists/welcome.rs).
--
-- WHY A COLUMN AND NOT ONLY trigger_config.list_id: the engine already matches a list trigger by
-- the uuid inside `trigger_config`, but a JSON key cannot be a foreign key. `lists` is the parent
-- here — deleting a list must delete its welcome automation rather than leave a rule whose list no
-- longer exists (which would look like a rule that silently never fires). `trigger_config.list_id`
-- stays and is written alongside, because that is what fire_list_trigger reads.
--
-- ONE RULE PER (list, channel): the unique index makes a double-create impossible even if two
-- requests race, and it is partial so every other rule shape is untouched.
--
-- THE TEMPLATES START AS A MARKED DRAFT, never invented sentences in the owner's voice. One
-- template per list per channel, so editing one list's wording can never change another list's.

-- ── 1. SMS consent on the contact (TCPA) ────────────────────────────────────────────────────────
-- A PHONE NUMBER ALONE IS NOT CONSENT. The gateway (MissedCall Respondr) is the fleet's source of
-- truth for the opt-in and for STOP; these columns are the local record the console shows, with the
-- provenance the card asks for: the number it applies to, when it was given, and where from.
-- Default FALSE, not TRUE: an absent tick is not permission.
ALTER TABLE public.contacts
    ADD COLUMN IF NOT EXISTS sms_opt_in boolean NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS sms_opt_in_at timestamp with time zone,
    ADD COLUMN IF NOT EXISTS sms_opt_in_source text,
    ADD COLUMN IF NOT EXISTS timezone text;

COMMENT ON COLUMN public.contacts.timezone IS
    'IANA name (America/New_York). The SMS quiet window is 09:00-20:00 in THIS zone; NULL falls '
    'back to the workspace booking calendar, then the fleet default.';

COMMENT ON COLUMN public.contacts.sms_opt_in IS
    'Local mirror of the fleet SMS gateway''s consent verdict. A number without this is never '
    'texted; the gateway re-checks the same consent before sending (TCPA).';
COMMENT ON COLUMN public.contacts.sms_opt_in_source IS
    'Where the consent came from (form, checkout, import, operator) — required provenance.';

-- ── 2. list-scoped automations ──────────────────────────────────────────────────────────────────
ALTER TABLE public.automation_rules
    ADD COLUMN IF NOT EXISTS list_id uuid REFERENCES public.lists(id) ON DELETE CASCADE;

COMMENT ON COLUMN public.automation_rules.list_id IS
    'The list a list-scoped automation belongs to (the welcome automation). NULL for every other '
    'rule. ON DELETE CASCADE so deleting a list cannot strand its automation.';

CREATE UNIQUE INDEX IF NOT EXISTS ux_automation_rules_list_channel
    ON public.automation_rules (list_id, action_type)
    WHERE list_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_automation_rules_tenant_list
    ON public.automation_rules (tenant_id, list_id)
    WHERE list_id IS NOT NULL;

-- ── 3. what a text costs, and the workspace's monthly ceiling ───────────────────────────────────
-- The SMS channel costs money per send. The panel shows the price and stops at the cap with a
-- visible reason instead of quietly spending the owner's money.
CREATE TABLE IF NOT EXISTS public.tenant_sms_settings (
    tenant_id uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    price_cents_per_message integer NOT NULL DEFAULT 3,
    monthly_cap_cents integer NOT NULL DEFAULT 2000,
    created_at timestamp with time zone NOT NULL DEFAULT now(),
    updated_at timestamp with time zone NOT NULL DEFAULT now()
);

COMMENT ON TABLE public.tenant_sms_settings IS
    'Per-workspace SMS pricing and monthly spend ceiling for list welcome texts. The run stops at '
    'the cap with a visible reason (welcome.rs).';

-- ── 4. BACKFILL every existing list ────────────────────────────────────────────────────────────
-- Idempotent by (list_id, action_type): a re-run inserts nothing. A customer who already has a
-- ListAdded rule keeps it; the welcome automation is added beside it because a list without one is
-- incomplete.
DO $$
DECLARE
    l RECORD;
    tpl_email uuid;
    tpl_sms uuid;
    body_email text;
    body_sms text;
BEGIN
    FOR l IN SELECT id, tenant_id, name FROM public.lists LOOP
        body_email := E'Hi {{first_name}},\n\n'
            || '[Draft — write your welcome message for the "' || l.name || '" list here. '
            || 'Replace this line with your own words before this email reaches a real contact.]'
            || E'\n\n{{brand_name}}';
        body_sms := '[Draft] Welcome to {{brand_name}}. Replace this line with your own text.';

        -- EMAIL: ON, 60 seconds.
        IF NOT EXISTS (
            SELECT 1 FROM public.automation_rules
             WHERE list_id = l.id AND action_type = 'send_email'
        ) THEN
            INSERT INTO public.message_templates (tenant_id, name, channel, subject, body)
            VALUES (l.tenant_id, 'Welcome email — ' || l.name, 'email',
                    'Welcome to {{brand_name}}', body_email)
            RETURNING id INTO tpl_email;

            INSERT INTO public.automation_rules
                (id, tenant_id, name, description, trigger_type, trigger_config, action_type,
                 action_config, is_active, list_id)
            VALUES
                (uuid_generate_v4(), l.tenant_id, 'Welcome email — ' || l.name,
                 'Sent 60 seconds after a contact joins this list. Edit the wait, the wording or '
                 'switch it off here; no other list changes.',
                 'ListAdded',
                 jsonb_build_object(
                     'welcome', true,
                     'channel', 'email',
                     'list_id', l.id::text,
                     'delay_seconds', 60,
                     'default_cadence', true,
                     'cadence_step', 'list_welcome'
                 ),
                 'send_email',
                 jsonb_build_object('template_id', tpl_email::text),
                 true, l.id);
        END IF;

        -- SMS: OFF by default (a text needs a recorded opt-in and costs money per send).
        IF NOT EXISTS (
            SELECT 1 FROM public.automation_rules
             WHERE list_id = l.id AND action_type = 'send_sms'
        ) THEN
            INSERT INTO public.message_templates (tenant_id, name, channel, subject, body)
            VALUES (l.tenant_id, 'Welcome text — ' || l.name, 'sms', NULL, body_sms)
            RETURNING id INTO tpl_sms;

            INSERT INTO public.automation_rules
                (id, tenant_id, name, description, trigger_type, trigger_config, action_type,
                 action_config, is_active, list_id)
            VALUES
                (uuid_generate_v4(), l.tenant_id, 'Welcome text — ' || l.name,
                 'A welcome text 60 seconds after a contact with a recorded SMS opt-in joins this '
                 'list. Off until you switch it on; the fleet SMS gateway sends it.',
                 'ListAdded',
                 jsonb_build_object(
                     'welcome', true,
                     'channel', 'sms',
                     'list_id', l.id::text,
                     'delay_seconds', 60,
                     'default_cadence', true,
                     'cadence_step', 'list_welcome'
                 ),
                 'send_sms',
                 jsonb_build_object('template_id', tpl_sms::text),
                 false, l.id);
        END IF;
    END LOOP;
END $$;

-- One settings row per workspace, so the panel always has a price and a ceiling to show.
INSERT INTO public.tenant_sms_settings (tenant_id)
SELECT id FROM public.tenants
ON CONFLICT (tenant_id) DO NOTHING;
