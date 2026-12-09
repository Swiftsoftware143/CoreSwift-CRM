-- 280 — the `industries` VIEW was a hole in the tenant separation (measured 2026-12-09).
--
-- WHY
--   A view that is NOT `security_invoker` executes with its OWNER's privileges. `public.industries`
--   is owned by `swift`, and on this install `swift` is `rolsuper = t` and `rolbypassrls = t`. RLS
--   never binds a superuser (FORCE included), so every query THROUGH the view ran with the policy
--   switched off and returned EVERY workspace's rows.
--
--   Measured, twice, with independent methods (2026-12-09, default lane):
--     * as `app_coreswiftcrm` (NOSUPERUSER, NOBYPASSRLS) with `app.tenant_id` set to another
--       workspace (bvpp, 83d6597c-…):  `select count(*) from industries`               -> 2
--                                      `select count(*) from user_industry_dashboards` -> 0
--     * the same reading with `BEGIN; SET LOCAL ROLE app_coreswiftcrm; …; ROLLBACK;`      -> 2 / 0
--   and with NO scope set at all the view answered 2 — i.e. fail-OPEN, where the base table's own
--   policy fails CLOSED. The base table was correct; this view was the hole, and it is the ONLY view
--   in the schema.
--
-- FIX
--   `security_invoker = true` (PostgreSQL 15+; this server is 16.14) runs the view as the CALLER, so
--   the base table's ENABLE + FORCE policy applies and an unscoped query matches NOTHING. A
--   service-scope caller (`app.service = 'on'`, platform admin and declared system work) still sees
--   every row, which is by design.
--
-- Idempotent by statement; safe to re-run on an install that already carries the option.
DO $$
BEGIN
    IF EXISTS (
        SELECT 1
          FROM pg_class c
          JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = 'public'
           AND c.relname = 'industries'
           AND c.relkind = 'v'
    ) THEN
        EXECUTE 'ALTER VIEW public.industries SET (security_invoker = true)';
    END IF;
END $$;
