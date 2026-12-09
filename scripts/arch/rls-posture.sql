-- rls-posture.sql — the boot gate's predicate, runnable by hand (kanban t_d7a3b27f).
--
--   psql "$DATABASE_URL" -f scripts/arch/rls-posture.sql
--
-- Every row is a DEFECT. Empty output = every tenant table is ENABLE + FORCE row-level secured and
-- carries at least one policy. Exit-status-wise this is a query, so the caller judges: 0 rows = ok.
SELECT 'tenant table WITHOUT enable+force RLS' AS defect, c.relname AS object
  FROM pg_class c
  JOIN pg_namespace n ON n.oid = c.relnamespace
 WHERE n.nspname = 'public' AND c.relkind = 'r' AND c.relname <> '_sqlx_migrations'
   AND (c.relname = 'tenants'
        OR EXISTS (SELECT 1 FROM information_schema.columns ic
                    WHERE ic.table_schema = 'public' AND ic.table_name = c.relname
                      AND ic.column_name = 'tenant_id'))
   AND NOT (c.relrowsecurity AND c.relforcerowsecurity)
UNION ALL
SELECT 'RLS enabled but NO policy', c.relname
  FROM pg_class c
  JOIN pg_namespace n ON n.oid = c.relnamespace
 WHERE n.nspname = 'public' AND c.relkind = 'r' AND c.relrowsecurity
   AND NOT EXISTS (SELECT 1 FROM pg_policies p
                    WHERE p.schemaname = 'public' AND p.tablename = c.relname)
UNION ALL
-- A table with a tenant-shaped reference but no `tenant_id` is a tenant table the ENABLE+FORCE
-- loop cannot see: it ships with NO database-side boundary.
SELECT 'tenant reference but NO tenant_id', c.relname
  FROM pg_class c
  JOIN pg_namespace n ON n.oid = c.relnamespace
 WHERE n.nspname = 'public' AND c.relkind = 'r'
   AND EXISTS (SELECT 1 FROM information_schema.columns ic
                WHERE ic.table_schema = 'public' AND ic.table_name = c.relname
                  AND ic.column_name IN ('tenant_ref', 'aid', 'account_id', 'account_tenant_id',
                                         'owner_tenant_id', 'referred_tenant_id'))
   AND NOT EXISTS (SELECT 1 FROM information_schema.columns ic2
                    WHERE ic2.table_schema = 'public' AND ic2.table_name = c.relname
                      AND ic2.column_name = 'tenant_id')
ORDER BY 1, 2;
