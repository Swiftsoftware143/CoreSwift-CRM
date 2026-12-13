-- 297 — the welcome text's PRICE TABLE IS A TENANT TABLE, and it shipped without row-level
-- security (2026-12-12, kanban t_ea3474c1).
--
-- `tenant_sms_settings` was created by 296 with a `tenant_id` primary key and NO policy, so the
-- architecture gate flagged it the moment it existed (B1 tenant table without RLS, B4 zero
-- policies) and the deploy refused. The gate was right: a settings table that any session can read
-- is a workspace's price and monthly ceiling exposed to every other workspace, and it is exactly the
-- class of row the boot tenancy posture check counts (`tenant_tables` vs `forced_tables`).
--
-- WHO READS IT. Exactly one statement — `welcome::sms_settings` (`WHERE tenant_id = $1`) — reached
-- from two scopes:
--   * the console's GET /api/lists/:id/welcome, which runs in the caller's TENANT scope;
--   * the drain that executes a queued welcome text, which runs in the SERVICE scope (the wake loop
--     and the 60-second pass are declared system work, see migrations/294's sibling fix).
-- The standard `tenant_isolation` policy admits both and refuses a session with no scope, which is
-- the fail-closed default every other tenant table already has.
--
-- No index is added here: `tenant_id` is the PRIMARY KEY, so a tenant predicate is already a unique
-- index scan.
--
-- Idempotent: safe on a re-run and on an install where a DBA already closed the table.

ALTER TABLE public.tenant_sms_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.tenant_sms_settings FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.tenant_sms_settings;
CREATE POLICY tenant_isolation ON public.tenant_sms_settings
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.tenant_sms_settings IS
    'Per-workspace SMS price and monthly spend ceiling for list welcome texts. ENABLE + FORCE '
    'row-level security with the standard tenant_isolation policy: a workspace reads its own row, '
    'declared service work (the drain that sends a queued text) reads any, and a session with no '
    'scope reads nothing (migrations/297).';
