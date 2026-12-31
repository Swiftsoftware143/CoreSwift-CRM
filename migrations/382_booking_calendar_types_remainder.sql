-- 382_booking_calendar_types_remainder.sql
-- CARD 19 REMAINDER (kanban t_506b5608): the nine parts the Card 19 "Calendar Types" job listed
-- but never built. Additive and idempotent.
--
--   kind            two more calendar kinds: 'multi_day' (a project that spans N OPEN days) and
--                   'service_call' (a visit offered only when a crew with the right skill is free,
--                   including travel time)
--   waiting_list    a customer who arrives when every time is full leaves their name; the owner
--                   sees the list on the calendar screen and the first waiter is offered a freed slot
--   crew_links      a private link per crew member / subcontractor: their own jobs only, expiring,
--                   switch-off-able, gated by a code sent to the phone on file
--   crew_photos     a photo a crew member adds to a job (stored in the database, like the logo)
--   public_code     a random booking code the after-booking page receives — never a name, email,
--                   amount or the manage credential
--
-- Settings-only parts (blocked_dates, cutoff, after_booking, project.days, service_call) ride the
-- existing booking_calendars.settings jsonb: no schema change is needed for them.

-- ---------------------------------------------------------------- two more kinds
ALTER TABLE booking_calendars DROP CONSTRAINT IF EXISTS booking_calendars_kind_chk;
ALTER TABLE booking_calendars
    ADD CONSTRAINT booking_calendars_kind_chk
    CHECK (kind IN ('appointment', 'inventory', 'date_range', 'multi_day', 'service_call'));

-- ---------------------------------------------------------------- waiting list
CREATE TABLE IF NOT EXISTS public.booking_waiting_list (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    calendar_id uuid NOT NULL,
    resource_id uuid,
    name        text NOT NULL,
    email       text NOT NULL,
    phone       text,
    day_from    date,
    day_to      date,
    note        text NOT NULL DEFAULT '',
    status      text NOT NULL DEFAULT 'waiting'
                CHECK (status IN ('waiting', 'offered', 'booked', 'cancelled')),
    offered_at  timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, calendar_id) REFERENCES public.booking_calendars (tenant_id, id) ON DELETE CASCADE
);

COMMENT ON TABLE public.booking_waiting_list IS
  'Customers who asked to be told when a time opens on a booking calendar. One row per request.';

CREATE INDEX IF NOT EXISTS booking_waiting_list_calendar_idx
    ON public.booking_waiting_list (tenant_id, calendar_id, status);

ALTER TABLE public.booking_waiting_list ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.booking_waiting_list FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.booking_waiting_list;
CREATE POLICY tenant_isolation ON public.booking_waiting_list
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

-- ---------------------------------------------------------------- crew links
CREATE TABLE IF NOT EXISTS public.booking_crew_links (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    calendar_id      uuid NOT NULL,
    resource_id      uuid NOT NULL REFERENCES booking_resources(id) ON DELETE CASCADE,
    link_digest      text NOT NULL UNIQUE,
    phone            text NOT NULL,
    expires_at       timestamptz NOT NULL,
    revoked_at       timestamptz,
    code_digest      text,
    code_expires_at  timestamptz,
    verified_at      timestamptz,
    created_at       timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, calendar_id) REFERENCES public.booking_calendars (tenant_id, id) ON DELETE CASCADE
);

COMMENT ON TABLE public.booking_crew_links IS
  'A private link for one crew member or subcontractor on one calendar. Only the digest of the link and of the phone code is stored.';

CREATE INDEX IF NOT EXISTS booking_crew_links_calendar_idx
    ON public.booking_crew_links (tenant_id, calendar_id);

ALTER TABLE public.booking_crew_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.booking_crew_links FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.booking_crew_links;
CREATE POLICY tenant_isolation ON public.booking_crew_links
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

-- ---------------------------------------------------------------- crew photos
CREATE TABLE IF NOT EXISTS public.booking_crew_photos (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    calendar_id uuid NOT NULL,
    resource_id uuid NOT NULL,
    booking_id  uuid NOT NULL REFERENCES booking_bookings(id) ON DELETE CASCADE,
    content_type text NOT NULL,
    bytes       bytea NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, calendar_id) REFERENCES public.booking_calendars (tenant_id, id) ON DELETE CASCADE
);

COMMENT ON TABLE public.booking_crew_photos IS
  'A photo a crew member added to one of their own jobs. Stored in the database so it survives a container restart.';

CREATE INDEX IF NOT EXISTS booking_crew_photos_booking_idx
    ON public.booking_crew_photos (tenant_id, booking_id);

ALTER TABLE public.booking_crew_photos ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.booking_crew_photos FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.booking_crew_photos;
CREATE POLICY tenant_isolation ON public.booking_crew_photos
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

-- ---------------------------------------------------------------- the after-booking code
ALTER TABLE public.booking_orders
    ADD COLUMN IF NOT EXISTS public_code text;

COMMENT ON COLUMN public.booking_orders.public_code IS
  'A random booking code handed to the after-booking page. Carries no name, email, amount, or manage credential.';

CREATE INDEX IF NOT EXISTS booking_orders_public_code_idx
    ON public.booking_orders (tenant_id, public_code);
