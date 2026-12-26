-- 320 — ai_action_plans joins FORCE ROW LEVEL SECURITY (kanban t_fdf92ecf).
--
-- WHY
--   migrations/299 created `ai_action_plans` and turned on ENABLE ROW LEVEL SECURITY with a policy
--   that already states the tenant rule (USING + WITH CHECK on `app.tenant_id` / `app.service`), but
--   it never set FORCE. Without FORCE the table OWNER bypasses its own policy, and the boot posture
--   check (`src/db.rs::verify_tenancy_posture`) requires ENABLE **and** FORCE on every tenant table —
--   so every boot logged `TENANCY POSTURE IS NOT ENFORCING … tenant_tables=217 forced_tables=216`
--   and the one table behind it was `ai_action_plans` (relrowsecurity=t, relforcerowsecurity=f).
--
-- WHAT THIS DOES
--   Sets the one missing catalog flag on the existing table. Additive: no column, no data, no
--   policy change — the policy from 299 (`ai_action_plans_tenant_isolation`, FOR ALL, USING +
--   WITH CHECK) is kept byte-for-byte. The app role is `app_coreswiftcrm` (non-owner, NOBYPASSRLS),
--   which the ENABLE flag already bound; FORCE additionally binds the table owner, and only a
--   superuser (the migration role `swift`) stays exempt — that role serves no customer query.
--
-- CODE PATHS (checked before the flip)
--   `src/ai/actions.rs` is the only reader/writer of this table: the plan INSERT, the apply claim
--   (`UPDATE … WHERE tenant_id = $1 AND id = $2 AND applied_at IS NULL RETURNING …`) and the result
--   write (`UPDATE … WHERE tenant_id = $1 AND id = $2`). All three run on the app pool with
--   `tenant_id` bound from the caller's claims, so the policy already matched them; no SELECT runs
--   unscoped and no owner-pool job touches this table.
--
-- IDEMPOTENT — re-asserting ALTER TABLE … ENABLE/FORCE and re-dropping nothing is a no-op.
--
-- expand-of: none (no SET NOT NULL, no column added).

ALTER TABLE public.ai_action_plans ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.ai_action_plans FORCE ROW LEVEL SECURITY;

-- The migration refuses to "succeed" while any tenant table is still unforced (same guard as 277 §6).
DO $$
DECLARE
    n int;
    names text;
BEGIN
    SELECT count(*), string_agg(c.relname, ', ' ORDER BY c.relname)
      INTO n, names
      FROM pg_class c JOIN pg_namespace ns ON ns.oid = c.relnamespace
     WHERE ns.nspname = 'public' AND c.relkind = 'r'
       AND EXISTS (SELECT 1 FROM information_schema.columns ic
                    WHERE ic.table_schema = 'public' AND ic.table_name = c.relname
                      AND ic.column_name = 'tenant_id')
       AND NOT (c.relrowsecurity AND c.relforcerowsecurity);
    IF n > 0 THEN
        RAISE EXCEPTION 'rls: % tenant table(s) still without ENABLE+FORCE RLS: %', n, names;
    END IF;
    RAISE NOTICE 'rls: every tenant table is ENABLE + FORCE ROW LEVEL SECURITY';
END
$$;
