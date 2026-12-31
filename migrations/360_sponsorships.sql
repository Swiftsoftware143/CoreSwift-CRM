-- 360_sponsorships.sql — SPONSORSHIP RECORDS AND REBOOKING (kanban t_a3ccbad0, Card 16)
--
-- WHAT THE BOX HAD AFTER 359 (measured): ten city ad-slot calendars with fixed-price positions
-- (slots, bookings, orders, capture tags) and two DRAFT "Sponsorship ending reminder" automations
-- whose copy still carried `[city]`, `[date]` and `[Rebook my sponsorship]` placeholders. There was
-- no sponsorship record, no end date to name in a message, no rebook link, no "rebooked" fact, and
-- no Lapsed Sponsors list.
--
-- WHAT THIS ADDS (all additive; idempotent; safe to re-run):
--   1. `sponsorships` — ONE record per sponsor, city (calendar) and placement (resource): start
--      date, end date (the last booked slot), status (upcoming / active / ended / rebooked), and
--      the acknowledgement of a rebook and of the lapse. Created from every ad-slot booking.
--   2. `sponsorship_reminders` — the two ending reminders (30 and 7 days before the end date),
--      scheduled FROM the record. One row per (sponsorship, days before, end date) so moving the
--      end date schedules a fresh pair and cancels the old one; a rebooking cancels the rest.
--      subject/body/to_email hold exactly what was sent (or why it was held).
--   3. `sponsorship_events` — the once-only ledger of ending / rebooked / ended / lapsed facts, so
--      a trigger fires once per sponsorship and a job run twice writes nothing twice.
--   4. The two loaded reminder templates now carry the merge fields instead of the bracket
--      placeholders (same wording, same recipient-facing copy).
--
-- No destructive statement in this file.

-- 1. THE SPONSORSHIP RECORD ------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.sponsorships (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id          uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    calendar_id        uuid NOT NULL REFERENCES booking_calendars(id) ON DELETE CASCADE,
    resource_id        uuid NOT NULL REFERENCES booking_resources(id) ON DELETE CASCADE,
    contact_id         uuid REFERENCES contacts(id) ON DELETE SET NULL,
    sponsor_name       text NOT NULL DEFAULT '',
    sponsor_email      text NOT NULL,
    city               text NOT NULL DEFAULT '',
    city_slug          text NOT NULL DEFAULT '',
    placement          text NOT NULL DEFAULT '',
    start_date         date,
    end_date           date,
    -- The operator's own dates (a sponsorship recorded by hand that no booking row describes).
    manual_start_date  date,
    manual_end_date    date,
    status             text NOT NULL DEFAULT 'upcoming'
                       CHECK (status IN ('upcoming', 'active', 'ended', 'rebooked')),
    rebooked_at        timestamptz,
    rebooked_by        uuid REFERENCES public.sponsorships(id) ON DELETE SET NULL,
    ended_at           timestamptz,
    lapsed_at          timestamptz,
    ending_fired_at    timestamptz,
    source             text NOT NULL DEFAULT 'booking' CHECK (source IN ('booking', 'manual')),
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    UNIQUE (calendar_id, resource_id, sponsor_email)
);

CREATE INDEX IF NOT EXISTS sponsorships_tenant_idx
    ON public.sponsorships (tenant_id, end_date);
CREATE INDEX IF NOT EXISTS sponsorships_city_email_idx
    ON public.sponsorships (tenant_id, calendar_id, sponsor_email);
CREATE INDEX IF NOT EXISTS sponsorships_contact_idx
    ON public.sponsorships (tenant_id, contact_id);

ALTER TABLE public.sponsorships ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.sponsorships FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.sponsorships;
CREATE POLICY tenant_isolation ON public.sponsorships
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.sponsorships IS
    'One sponsorship: a sponsor (email), a city (booking_calendars ad-slot calendar), a placement (booking_resources). start_date..end_date spans the booked slots (end_date = the last booked slot). status: upcoming | active | ended | rebooked. Sponsorships never renew or charge automatically. Tenant table under tenant_isolation.';

-- 2. THE ENDING REMINDERS --------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.sponsorship_reminders (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id           uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    sponsorship_id      uuid NOT NULL REFERENCES public.sponsorships(id) ON DELETE CASCADE,
    days_before         integer NOT NULL CHECK (days_before > 0),
    due_date            date NOT NULL,
    anchor              date NOT NULL,
    status              text NOT NULL DEFAULT 'scheduled'
                        CHECK (status IN ('scheduled', 'sent', 'cancelled', 'skipped', 'held', 'failed')),
    template_id         uuid,
    to_email            text,
    subject             text,
    body                text,
    outbound_message_id uuid,
    sent_at             timestamptz,
    held_at             timestamptz,
    reason              text,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    UNIQUE (sponsorship_id, days_before, anchor)
);

CREATE INDEX IF NOT EXISTS sponsorship_reminders_due_idx
    ON public.sponsorship_reminders (due_date)
    WHERE status = 'scheduled';
CREATE INDEX IF NOT EXISTS sponsorship_reminders_sp_idx
    ON public.sponsorship_reminders (tenant_id, sponsorship_id, due_date);

ALTER TABLE public.sponsorship_reminders ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.sponsorship_reminders FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.sponsorship_reminders;
CREATE POLICY tenant_isolation ON public.sponsorship_reminders
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.sponsorship_reminders IS
    'The sponsorship ending reminders scheduled from the sponsorship record (30 and 7 days before its end date). One row per (sponsorship, days_before, end_date): a later booked slot moves the end date and schedules a fresh pair, a rebooking cancels the rest. Holds what was sent (or why it was held). Tenant table under tenant_isolation.';

-- 3. THE ONCE-ONLY FACT LEDGER ---------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.sponsorship_events (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id      uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    sponsorship_id uuid NOT NULL REFERENCES public.sponsorships(id) ON DELETE CASCADE,
    kind           text NOT NULL,
    dedupe_key     text NOT NULL,
    detail         jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at     timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, dedupe_key)
);

CREATE INDEX IF NOT EXISTS sponsorship_events_sp_idx
    ON public.sponsorship_events (tenant_id, sponsorship_id, created_at);

ALTER TABLE public.sponsorship_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.sponsorship_events FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.sponsorship_events;
CREATE POLICY tenant_isolation ON public.sponsorship_events
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.sponsorship_events IS
    'Once-only ledger of sponsorship facts: created, ending (the end date arrived), rebooked, ended, lapsed, no_end_date. The unique dedupe_key is what keeps a trigger firing once per sponsorship. Tenant table under tenant_isolation.';

-- 4. THE LOADED REMINDER COPY NOW CARRIES THE MERGE FIELDS ----------------------------------
--
-- Same wording, same structure; the three bracket placeholders David loaded (`[city]`, `[date]`,
-- `[Rebook my sponsorship]`) become the catalogue tokens the sender fills from the sponsorship
-- record. The sign-off is the workspace's own business name instead of a typed one. An UPDATE by
-- id, so a workspace that renamed the template still gets its own wording touched only here.

UPDATE public.message_templates
   SET subject = 'Your {{sponsorship.city}} sponsorship ends {{sponsorship.end_date}}',
       body = E'Hi {{contact.first_name}},\n\nYour {{sponsorship.placement}} sponsorship in {{sponsorship.city}} ends on {{sponsorship.end_date}}. It won''t renew automatically, and you won''t be charged again.\n\nWant to keep your spot? Rebook here: {{sponsorship.rebook_link}}. You can also reply with any changes you''d like.\n\n— {{business.name}}',
       updated_at = now()
 WHERE id = '89d2a45a-f179-41e8-9512-f72e1df82812'
   AND tenant_id = '821f3ad5-26a8-4a74-be49-772c0798d568';

UPDATE public.message_templates
   SET subject = 'One week left on your {{sponsorship.city}} sponsorship',
       body = E'Hi {{contact.first_name}},\n\nYour {{sponsorship.placement}} sponsorship in {{sponsorship.city}} ends on {{sponsorship.end_date}}. To keep running without a gap, rebook here: {{sponsorship.rebook_link}}. If you''re finished for now, there''s nothing you need to do.\n\n— {{business.name}}',
       updated_at = now()
 WHERE id = '00762388-979c-4bd5-8e8f-bb748ea58f1d'
   AND tenant_id = '821f3ad5-26a8-4a74-be49-772c0798d568';

-- 5. THE TWO DRAFT RULES STAY THE REMINDER CONFIGURATION ------------------------------------
--
-- The sponsorship scheduler reads each rule's days_before and template_id (that IS the timing and
-- the copy David loaded). The rules stay switched OFF: the generic date.renewal scanner looks for a
-- contact field nothing writes, and the record's own scheduler is what sends — leaving them on
-- would be a second sender for the same two messages.

UPDATE public.automation_rules
   SET description = 'Reminder configuration: the sponsorship record''s own scheduler sends this copy (30 days before the end date) using the days_before and template on this rule. Leave this rule OFF — the sponsorship record is the sender.'
 WHERE tenant_id = '821f3ad5-26a8-4a74-be49-772c0798d568'
   AND trigger_type = 'date.renewal'
   AND trigger_config->>'field' = 'sponsor_renewal_date'
   AND (trigger_config->>'days_before')::int = 30
   AND is_active IS FALSE;

UPDATE public.automation_rules
   SET description = 'Reminder configuration: the sponsorship record''s own scheduler sends this copy (7 days before the end date) using the days_before and template on this rule. Leave this rule OFF — the sponsorship record is the sender.'
 WHERE tenant_id = '821f3ad5-26a8-4a74-be49-772c0798d568'
   AND trigger_type = 'date.renewal'
   AND trigger_config->>'field' = 'sponsor_renewal_date'
   AND (trigger_config->>'days_before')::int = 7
   AND is_active IS FALSE;
