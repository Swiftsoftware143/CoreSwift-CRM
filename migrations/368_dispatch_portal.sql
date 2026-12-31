-- 368_dispatch_portal.sql — THE SUBCONTRACTOR PORTAL (kanban t_e5e36ed6).
--
-- The subcontractor is not a CoreSwift user: they get a LINK, and the link is the credential. One
-- link is minted when a job is sent to them and scoped to that job and that subcontractor only —
-- so a forwarded link can never reach a second job or another business's work.
--
-- Additive and idempotent:
--   1. `dispatch_jobs.pay_cents` — what the job pays the subcontractor, so the portal can show the
--      pay on the job card before any work is done (the payout row itself is only written when the
--      work is finished).
--   2. `dispatch_portal_links` — one row per link: a 64-character random token, the job and the
--      subcontractor it is scoped to, and an expiry (14 days) so an old link in a text thread
--      cannot be used months later.

ALTER TABLE public.dispatch_jobs ADD COLUMN IF NOT EXISTS pay_cents bigint;

CREATE TABLE IF NOT EXISTS public.dispatch_portal_links (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    job_id        uuid NOT NULL,
    contractor_id uuid NOT NULL,
    token         text NOT NULL UNIQUE,
    expires_at    timestamptz NOT NULL,
    revoked_at    timestamptz,
    created_at    timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, job_id) REFERENCES public.dispatch_jobs (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, contractor_id) REFERENCES public.dispatch_contractors (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS dispatch_portal_links_job_idx
    ON public.dispatch_portal_links (tenant_id, job_id, created_at DESC);

ALTER TABLE public.dispatch_portal_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.dispatch_portal_links FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.dispatch_portal_links;
CREATE POLICY tenant_isolation ON public.dispatch_portal_links
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');
