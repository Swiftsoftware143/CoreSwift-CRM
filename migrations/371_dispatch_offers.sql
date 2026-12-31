-- 371_dispatch_offers.sql — OFFERS: expiry, re-offer, and offer-to-all (kanban t_e5e36ed6).
--
-- One row per (job, subcontractor) OFFER. The single-subcontractor job (assign) is the degenerate
-- case: one offer, accepted by the subcontractor it names. Offering a job to SEVERAL subcontractors
-- at once is the same table with several rows — the first to accept wins and every other row is
-- closed, which is why the accept has to be an atomic claim on the job row.
--
--   pending    the offer is out and waiting
--   accepted   this subcontractor took the job (exactly ONE row per job can ever be accepted)
--   expired    the offer window passed (the sweep closes these and the job goes back to 'booked')
--   withdrawn  the owner pulled it (cancel, reassign to somebody explicitly)
--
-- Additive and idempotent.

CREATE TABLE IF NOT EXISTS public.dispatch_offers (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    job_id        uuid NOT NULL,
    contractor_id uuid NOT NULL,
    status        text NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'accepted', 'expired', 'withdrawn')),
    expires_at    timestamptz NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    closed_at     timestamptz,
    UNIQUE (tenant_id, job_id, contractor_id),
    FOREIGN KEY (tenant_id, job_id) REFERENCES public.dispatch_jobs (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, contractor_id) REFERENCES public.dispatch_contractors (tenant_id, id) ON DELETE CASCADE
);

-- ONE accepted offer per job, enforced by the database and not by hoping the race never happens.
CREATE UNIQUE INDEX IF NOT EXISTS dispatch_offers_one_winner_idx
    ON public.dispatch_offers (tenant_id, job_id)
    WHERE status = 'accepted';

CREATE INDEX IF NOT EXISTS dispatch_offers_open_idx
    ON public.dispatch_offers (tenant_id, job_id, status);

CREATE INDEX IF NOT EXISTS dispatch_offers_expiry_idx
    ON public.dispatch_offers (expires_at)
    WHERE status = 'pending';

ALTER TABLE public.dispatch_offers ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.dispatch_offers FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.dispatch_offers;
CREATE POLICY tenant_isolation ON public.dispatch_offers
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');
