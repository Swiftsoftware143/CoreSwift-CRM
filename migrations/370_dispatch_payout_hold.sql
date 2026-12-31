-- 370_dispatch_payout_hold.sql — THE PAYOUT HOLD (kanban t_e5e36ed6, David 2026-12-30).
--
-- The money rule the whole dispatch arm is built on: `done` is NOT paid. This migration adds the
-- three things that stand between "the subcontractor says the work is done" and "the subcontractor
-- has the money":
--
--   1. `checklist` — the mandatory items the owner requires for THIS job (before photo, after
--      photo, site clean …). Marked off from the subcontractor's portal; Complete is refused while
--      any item is still open, so the checklist is a gate and not a note.
--   2. THE CUSTOMER'S SIGN-OFF — `dispatch_signoff_links` (one link per job, minted when the work is
--      marked done, scoped to that job) and the answers on the job itself: `signoff_at`,
--      `signoff_rating` (1..5), `signoff_problem` (what they reported, if anything).
--   3. THE 72-HOUR RELEASE — `signoff_deadline` is written when the job is completed. A subcontractor
--      is NEVER left unpaid because a customer went quiet: when the deadline passes with NO problem
--      reported, the payout is released automatically (`released_by = 'auto_72h'`). A reported
--      problem holds it for the owner.
--
-- Additive and idempotent.

ALTER TABLE public.dispatch_jobs
    ADD COLUMN IF NOT EXISTS checklist         jsonb NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN IF NOT EXISTS signoff_deadline  timestamptz,
    ADD COLUMN IF NOT EXISTS signoff_at        timestamptz,
    ADD COLUMN IF NOT EXISTS signoff_rating    smallint,
    ADD COLUMN IF NOT EXISTS signoff_problem   text,
    ADD COLUMN IF NOT EXISTS released_by       text;

-- The sweep that releases a held payout asks "which completed jobs are past their sign-off
-- deadline, with no problem reported, and still unpaid?" — one partial index keeps it cheap.
CREATE INDEX IF NOT EXISTS dispatch_jobs_hold_sweep_idx
    ON public.dispatch_jobs (tenant_id, signoff_deadline)
    WHERE status = 'done';

CREATE TABLE IF NOT EXISTS public.dispatch_signoff_links (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    job_id     uuid NOT NULL,
    token      text NOT NULL UNIQUE,
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (tenant_id, job_id) REFERENCES public.dispatch_jobs (tenant_id, id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS dispatch_signoff_links_job_idx
    ON public.dispatch_signoff_links (tenant_id, job_id, created_at DESC);

ALTER TABLE public.dispatch_signoff_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.dispatch_signoff_links FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.dispatch_signoff_links;
CREATE POLICY tenant_isolation ON public.dispatch_signoff_links
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');
