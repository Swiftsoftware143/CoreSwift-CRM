-- 369_calendar_automation_links.sql — a booking calendar in the automation dropdown (kanban t_1064fdee, Card 19).
--
-- "A calendar created here appears in the automation dropdown without any extra setup." The
-- dropdown lists this account's OWN calendars by name and saves the calendar's ID — never its web
-- address — so a renamed calendar or a new address still sends the right link at send time.
--
--   1. `message_templates.calendar_id` — the calendar a saved template's booking link points at.
--   2. `automation_rules.paused_reason` — set when an automation that sends a calendar link is
--      PARKED because the calendar it names was deleted or switched off: the rule stays visible,
--      says why, and sends nothing (never a dead link).
--
-- Additive and idempotent: two nullable columns, no row rewritten.

ALTER TABLE public.message_templates
    ADD COLUMN IF NOT EXISTS calendar_id uuid;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'message_templates_calendar_id_fkey'
    ) THEN
        ALTER TABLE public.message_templates
            ADD CONSTRAINT message_templates_calendar_id_fkey
            FOREIGN KEY (calendar_id) REFERENCES public.booking_calendars (id) ON DELETE SET NULL;
    END IF;
END $$;

ALTER TABLE public.automation_rules
    ADD COLUMN IF NOT EXISTS paused_reason text;

-- "which automations point at this calendar?" — the console's Use-it-in-automations panel reads
-- this without scanning every rule row.
CREATE INDEX IF NOT EXISTS automation_rules_action_calendar_idx
    ON public.automation_rules (tenant_id, (action_config ->> 'calendar_id'))
    WHERE action_config ? 'calendar_id';
