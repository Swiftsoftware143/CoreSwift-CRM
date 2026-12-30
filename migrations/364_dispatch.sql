-- 364_dispatch.sql — THE DISPATCH ARM (kanban t_e5e36ed6, David 2026-12-30)
--
-- CoreSwift owns the BOOKING; dispatch owns the WORK that fulfils it. This migration adds the work
-- record and nothing else — no existing row is touched, nothing is deleted, every statement is
-- idempotent so a re-run is harmless.
--
-- WHAT THIS ADDS:
--   1. `dispatch_contractors` — the subcontractors a workspace can send work to (drives the
--      directory's "Best of" tab). `niches` stays DATA (text[]), never an enum: the fifteen
--      niches are a list the product may change without a migration.
--   2. `dispatch_jobs` — ONE job per booking. `(tenant_id, booking_id)` is UNIQUE and that is the
--      idempotency key the directory's retried call collapses onto, so a retry returns the same
--      job instead of making a second one.
--   3. `dispatch_job_proof` — the photos and the GPS of the work: the evidence a job is done.
--   4. `dispatch_job_events` — every status move, who made it and when: the audit trail behind
--      `job.status_changed`.
--   5. `dispatch_payouts` — what the subcontractor is owed. A job is only ever `paid` once its
--      payout is CONFIRMED, so `done` never means paid.
--
-- SHIPS OFF: there is no column here for the switch — it rides `tenants.settings` at
-- `dispatch.enabled` (default absent = off), so activation is a setting, never a code change.

-- 1. THE SUBCONTRACTORS -------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.dispatch_contractors (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name        text NOT NULL,
    email       text NOT NULL DEFAULT '',
    phone       text NOT NULL DEFAULT '',
    status      text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'inactive')),
    niches      text[] NOT NULL DEFAULT '{}',
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, id)
);

-- An address is unique per workspace only when one was given: two contractors with no address on
-- file must not collide.
CREATE UNIQUE INDEX IF NOT EXISTS dispatch_contractors_email_idx
    ON public.dispatch_contractors (tenant_id, lower(email))
    WHERE email <> '';

CREATE INDEX IF NOT EXISTS dispatch_contractors_tenant_status_idx
    ON public.dispatch_contractors (tenant_id, status);

-- 2. THE WORK -------------------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.dispatch_jobs (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- The directory's own booking id, kept verbatim (text: the shape is the caller's, not ours).
    booking_id       text NOT NULL,
    customer         jsonb NOT NULL DEFAULT '{}'::jsonb,
    niche            text NOT NULL DEFAULT '',
    scheduled_at     timestamptz,
    location         jsonb NOT NULL DEFAULT '{}'::jsonb,
    status           text NOT NULL DEFAULT 'booked'
        CHECK (status IN ('booked', 'assigned', 'accepted', 'en_route', 'in_progress', 'done', 'paid', 'cancelled')),
    subcontractor_id uuid,
    paid             boolean NOT NULL DEFAULT false,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    -- THE IDEMPOTENCY KEY: a retried create for one booking lands on the row it already made.
    UNIQUE (tenant_id, booking_id),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, subcontractor_id)
        REFERENCES public.dispatch_contractors (tenant_id, id)
);

CREATE INDEX IF NOT EXISTS dispatch_jobs_tenant_status_idx
    ON public.dispatch_jobs (tenant_id, status);
CREATE INDEX IF NOT EXISTS dispatch_jobs_tenant_scheduled_idx
    ON public.dispatch_jobs (tenant_id, scheduled_at);
CREATE INDEX IF NOT EXISTS dispatch_jobs_contractor_idx
    ON public.dispatch_jobs (tenant_id, subcontractor_id, scheduled_at);

-- 3. THE PROOF ------------------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.dispatch_job_proof (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    job_id      uuid NOT NULL,
    photo_url   text NOT NULL,
    gps         jsonb,
    submitted_by uuid,
    created_at  timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, job_id) REFERENCES public.dispatch_jobs (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS dispatch_job_proof_job_idx
    ON public.dispatch_job_proof (tenant_id, job_id);

-- 4. THE MOVES ------------------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.dispatch_job_events (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    job_id      uuid NOT NULL,
    from_status text,
    to_status   text NOT NULL,
    actor_id    uuid,
    metadata    jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at  timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, job_id) REFERENCES public.dispatch_jobs (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS dispatch_job_events_job_idx
    ON public.dispatch_job_events (tenant_id, job_id, created_at);

-- 5. THE MONEY ------------------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.dispatch_payouts (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id          uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    job_id             uuid NOT NULL,
    contractor_id      uuid NOT NULL,
    amount_cents       bigint NOT NULL CHECK (amount_cents >= 0),
    currency           char(3) NOT NULL DEFAULT 'USD',
    status             text NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'processing', 'paid', 'failed', 'cancelled')),
    external_reference text,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    paid_at            timestamptz,
    UNIQUE (tenant_id, job_id),
    FOREIGN KEY (tenant_id, job_id) REFERENCES public.dispatch_jobs (tenant_id, id),
    FOREIGN KEY (tenant_id, contractor_id) REFERENCES public.dispatch_contractors (tenant_id, id)
);

-- TENANCY (the fleet standard, exactly as 361_bids.sql writes it): forced row-level security, the
-- workspace from `app.tenant_id`, plus the service arm the background workers run on.
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY[
    'dispatch_contractors', 'dispatch_jobs', 'dispatch_job_proof',
    'dispatch_job_events', 'dispatch_payouts'
  ] LOOP
    EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', t);
    EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY', t);
    EXECUTE format('DROP POLICY IF EXISTS tenant_isolation ON public.%I', t);
    EXECUTE format(
        'CREATE POLICY tenant_isolation ON public.%I FOR ALL '
        'USING (tenant_id = nullif(current_setting(''app.tenant_id'', true), '''')::uuid '
        '       OR current_setting(''app.service'', true) = ''on'') '
        'WITH CHECK (tenant_id = nullif(current_setting(''app.tenant_id'', true), '''')::uuid '
        '       OR current_setting(''app.service'', true) = ''on'')', t);
  END LOOP;
END $$;
