-- 331 — BACKFILL the welcome automation onto the lists that were created OUTSIDE
-- `lists::welcome::ensure_for_list` (kanban t_c4757846).
--
-- David, 2026-12-11: "In each list you should have an automation set up - welcome email is always
-- going to be 60 seconds after the person gets on the list." A list without its welcome automation
-- is an INCOMPLETE list. Migration 296 gave every list that existed THEN the two channels and made
-- the list-create door mint them in the same transaction — but two OTHER writers insert list rows
-- directly and never called it:
--
--   * `src/webhooks/cross_app_tag_sync.rs` — creates "<App> Clients" lists for a sibling app's tag
--     sync (description 'Auto-created by FunnelSwift tag sync');
--   * `src/tag_provision_handler.rs`      — creates "FunnelSwift Leads" for the tag-provision door.
--
-- Measured live 2026-12-27: 7 of 242 lists had neither channel (5 × "Flawless Follow Up" inserted
-- 2026-12-22 with the NewOaks chat-assistant lead queue, plus 2 × "Multidirectory… Clients" from
-- the tag sync). Both writers now call `ensure_for_list` inside the list-create transaction; this
-- file repairs the rows that were already written before that.
--
-- IDEMPOTENT by (list_id, action_type): a re-run inserts nothing, and a list that already has a
-- channel keeps whatever the owner set on it (ON stays ON, a switched-off rule is NOT re-enabled).
-- Only a MISSING channel is minted, with the same draft shapes `ensure_for_list` writes:
-- email ON at 60 seconds, text OFF at 60 seconds, one template per list per channel.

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
