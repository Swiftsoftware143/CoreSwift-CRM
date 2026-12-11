-- RLS batch 2 (ARCHITECTURE.md v1, decision 4 "tenant isolation is defence in depth").
--
-- WHY THIS TABLE: `erasure_billing_retention` keeps the billing documents of DELETED workspaces — tax
-- retention requires the rows to outlive the tenant, so they deliberately have no `tenant_id` and no
-- foreign key to `tenants`. Measured 2026-12-11: the app role could read all 6 rows from ANY tenant
-- scope, because the table carried no policy. No code reads it (its only statement anywhere is the
-- purge's INSERT), so a policy here breaks no screen; it makes the database itself refuse a
-- cross-tenant read of erased customers' names, invoice lines and amounts.
--
-- WHY `erased_tenant_id` AND NOT `tenant_id`: the row must outlive its workspace, so the scoping column
-- cannot cascade. The predicate is the SAME SHAPE as the `tenants` root table's policy
-- (`id = GUC`), named for the column this table actually has.
--
-- WHY IT BINDS: the application connects as `app_coreswiftcrm`, which owns no table and has no
-- BYPASSRLS; this table is owned by `swift`. Ordinary ENABLE ROW LEVEL SECURITY therefore binds the
-- serving role. FORCE is set too, for symmetry with the tenant tables and so an accidental owner-role
-- read is not silently cross-tenant; on this box the owner is a superuser, and a superuser bypasses
-- even FORCE, so migrations, backfills and the erasure path are unaffected.
--
-- WHO STILL SEES IT: the workspace being erased performs the INSERT inside its own tenant-scoped
-- request (`app.tenant_id = itself`), so WITH CHECK passes and the retention copy is written exactly
-- as before. Declared system work (`app.service = 'on'`) sees every row. Every other tenant scope,
-- and the fail-closed unset scope, see none.

ALTER TABLE erasure_billing_retention ENABLE ROW LEVEL SECURITY;
ALTER TABLE erasure_billing_retention FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS erasure_billing_retention_isolation ON erasure_billing_retention;
CREATE POLICY erasure_billing_retention_isolation ON erasure_billing_retention
    USING (erased_tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (erased_tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE erasure_billing_retention IS
    'Billing documents retained after a workspace is erased (tax retention). Tenant-origin PII: RLS '
    'limits reads to the erasing workspace or declared system work (migrations/285).';
