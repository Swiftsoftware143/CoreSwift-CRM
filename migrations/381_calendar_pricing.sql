-- 381_calendar_pricing.sql — PER-CALENDAR PRICING MODE + THE CALCULATOR'S PRICE ON THE JOB
-- (kanban t_e5e36ed6, David 2026-12-31).
--
-- The owner prices a service ONE OF THREE WAYS, chosen per booking calendar:
--
--   fixed_bands  a band per size            "1-2 rooms $99 · 3-5 rooms $149 · 6+ $199"
--   computed     a base + a rate per unit   "$49 + $25 a room, fridge $15"
--   bundles      a fixed-price package list "Standard $129 · Deep $249"
--
-- The row is the OWNER'S decision, one per calendar. Absent = this calendar has no calculator, and
-- nothing behaves differently from before (the booking page simply offers no instant price).
--
-- The calculator (the public entry point) asks the questions the mode implies, and the price is
-- computed on the SERVER from these answers — never trusted from the page. When a job is created
-- with a quoted amount the server recomputes from the answers and refuses a mismatch, so a
-- tampered price cannot become a job; the checked amount and its arithmetic are kept on the job
-- (`price_cents`, `price_breakdown`) as the evidence.
--
-- Additive and idempotent.

-- The booking calendar is named TOGETHER with its tenant, so the calendar this price belongs to
-- can only ever be one of THIS workspace's own calendars (a bare calendar id would be satisfiable
-- by another tenant's row). (tenant_id, id) is already unique because id is the primary key; the
-- constraint exists so the composite foreign key below can name it.
ALTER TABLE public.booking_calendars
    DROP CONSTRAINT IF EXISTS booking_calendars_tenant_id_id_key;
ALTER TABLE public.booking_calendars
    ADD CONSTRAINT booking_calendars_tenant_id_id_key UNIQUE (tenant_id, id);

CREATE TABLE IF NOT EXISTS public.calendar_pricing (
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    calendar_id uuid NOT NULL,
    mode        text NOT NULL CHECK (mode IN ('fixed_bands', 'computed', 'bundles')),
    config      jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, calendar_id),
    FOREIGN KEY (tenant_id, calendar_id) REFERENCES public.booking_calendars (tenant_id, id) ON DELETE CASCADE
);

COMMENT ON TABLE public.calendar_pricing IS
  'How the owner prices one booking calendar: fixed bands, computed (base + per unit + add-ons) or bundles. Absent = no calculator on that calendar.';
COMMENT ON COLUMN public.calendar_pricing.config IS
  'The mode''s own fields (bands / base+per_unit+addons / bundles). Validated by src/booking/calculator.rs before it is stored.';

-- The tenant leads every index on a tenant table; the primary key (tenant_id, calendar_id) is the
-- only read this table needs (one row per calendar, by calendar).
ALTER TABLE public.calendar_pricing ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.calendar_pricing FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.calendar_pricing;
CREATE POLICY tenant_isolation ON public.calendar_pricing
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

-- THE PRICE THE CUSTOMER WAS QUOTED, ON THE JOB (nullable: a job made without a calculator keeps
-- behaving exactly as before). `price_cents` is what the CUSTOMER pays — `pay_cents` is what the
-- SUBCONTRACTOR is paid, a different number, and the two must never be confused.
ALTER TABLE public.dispatch_jobs
    ADD COLUMN IF NOT EXISTS price_cents     bigint,
    ADD COLUMN IF NOT EXISTS price_breakdown jsonb;

COMMENT ON COLUMN public.dispatch_jobs.price_cents IS
  'What the customer pays, as re-checked by the server from the calendar''s pricing answers. Not the subcontractor pay (pay_cents).';
COMMENT ON COLUMN public.dispatch_jobs.price_breakdown IS
  'The calculator answers + arithmetic that produced price_cents, kept as the evidence of the re-check.';

ALTER TABLE public.dispatch_jobs
    DROP CONSTRAINT IF EXISTS dispatch_jobs_price_cents_check;
ALTER TABLE public.dispatch_jobs
    ADD CONSTRAINT dispatch_jobs_price_cents_check
    CHECK (price_cents IS NULL OR price_cents >= 0);
