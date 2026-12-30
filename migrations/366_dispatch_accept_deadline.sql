-- 366_dispatch_accept_deadline.sql — the acceptance deadline on a dispatched job (kanban t_e5e36ed6).
--
-- Gate 1 of the four: once a job is SENT to a subcontractor the owner needs to know if it is not
-- taken. `accept_by` is the instant the acceptance is due; the dispatch board paints a job RED when
-- it is still `assigned` past that instant. The window is a per-account setting
-- (`tenants.settings -> dispatch -> accept_minutes`, default 60), never a constant.
--
-- Additive and idempotent: one nullable column on an existing table, no row rewritten.

ALTER TABLE public.dispatch_jobs ADD COLUMN IF NOT EXISTS accept_by timestamptz;

-- The board asks "which assigned jobs are past their acceptance deadline?" — a partial index keeps
-- that read off the table scan.
CREATE INDEX IF NOT EXISTS dispatch_jobs_awaiting_accept_idx
    ON public.dispatch_jobs (tenant_id, accept_by)
    WHERE status = 'assigned';
