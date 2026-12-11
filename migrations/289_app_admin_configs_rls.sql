-- RLS batch 6 (ARCHITECTURE.md v1, decision 4 "tenant isolation is defence in depth").
--
-- WHY THIS TABLE: `app_admin_configs` is the install-wide admin config store (app_slug -> jsonb),
-- the same class as `admin_settings` (migration 287): it is read and written only by the
-- platform-admin console, and the console's own hint says the connector layer may later read it at
-- call time ("base URL, tokens, feature flags"). It carries no `tenant_id`, so every tenant scope
-- that reached it read the whole install's config without a predicate.
--
-- MEASURED 2026-12-11, as the app role (`app_coreswiftcrm`) inside a real customer tenant scope
-- (`set_config('app.tenant_id', <a live tenant>, true)`, `app.service='off'`):
--
--   select count(*) from app_admin_configs -> 1   (the adaswift row; its jsonb is `{}` today)
--
-- So the exposure is one empty row today, but the table is the designated slot for platform base
-- URLs / tokens / feature flags. Closing it now keeps the class uniform and means a later operator
-- write cannot silently become tenant-visible.
--
-- WHY SERVICE-ONLY, no tenant arm: there is no owner column (an app_slug describes the install, not
-- a customer). The platform console is declared Service scope (`Scope::Service` doc: "the
-- platform-admin console").
--
-- WHY THE APPLICATION DOES NOT LOSE A READ: the only three readers/writers are
-- `get_admin_config`, `update_admin_config` and `list_admin_configs` in
-- `src/native_apps/handlers.rs`; THIS change wraps each query in `tenant_context::service(...)`.
-- Census 2026-12-11: `grep -rn app_admin_configs src` -> 3 queries (all in that file) plus the
-- GLOBAL_TABLES allowlist entry in `src/db.rs` (unchanged: the table still has no `tenant_id`,
-- which is all that allowlist asserts).
--
-- WHY IT BINDS: the application connects as `app_coreswiftcrm` (owns no table, no BYPASSRLS).
-- FORCE is set for symmetry with every other protected table; the owner role (`swift`) is a
-- superuser and bypasses both flags exactly as before.

ALTER TABLE app_admin_configs ENABLE ROW LEVEL SECURITY;
ALTER TABLE app_admin_configs FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS app_admin_configs_service_only ON app_admin_configs;
CREATE POLICY app_admin_configs_service_only ON app_admin_configs
    USING (current_setting('app.service', true) = 'on')
    WITH CHECK (current_setting('app.service', true) = 'on');

COMMENT ON TABLE app_admin_configs IS
    'Install-wide admin config by app_slug (base URLs, tokens, feature flags). RLS limits every '
    'read and write to declared system work; the platform-admin handlers in '
    'src/native_apps/handlers.rs read it inside tenant_context::service (migrations/289).';
