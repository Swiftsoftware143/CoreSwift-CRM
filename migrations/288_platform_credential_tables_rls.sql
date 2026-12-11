-- RLS batch 5 (ARCHITECTURE.md v1, decision 4 "tenant isolation is defence in depth").
--
-- WHY THESE TWO TABLES: they are the two remaining no-`tenant_id` tables that hold PLATFORM
-- credential / connector material, and neither carried a policy. Measured 2026-12-11, as the app
-- role (`app_coreswiftcrm`) inside a real customer tenant scope
-- (`set_config('app.tenant_id', <a live tenant>, true)`, `app.service='off'`):
--
--   select count(*) from telnyx_config      -> 1   (the platform SMS credential slot:
--                                                   api_key, webhook_secret, public_key)
--   select count(*) from native_apps        -> 5   (per-app connector auth_config envelopes)
--
-- So a scope meant to see ONE customer's rows could read the platform's messaging credential row
-- and every connector's credential envelope. Neither is a customer's data; both are the install's.
--
-- WHY SERVICE-ONLY, with no tenant arm: there is no per-tenant owner column to key on. A Telnyx
-- row is the DEPLOYMENT's fallback credential (used when a workspace has not brought its own key),
-- and a native_apps row describes a connector the whole install shares.
--
-- WHY THE APPLICATION DOES NOT LOSE A READ:
-- * `telnyx_config` readers inside tenant requests go through `get_global_config` in
--   `src/telnyx/handlers.rs`, which THIS change wraps in the declared Service scope
--   (`tenant_context::service`). The fallback credential is read as platform work; the row itself
--   never becomes visible to the tenant scope that triggered the send. The admin Telnyx panel
--   (`src/admin_actions/telnyx_config.rs`) already runs inside `admin_service_scope`.
-- * `native_apps` has NO query reader at all (census 2026-12-11: `grep -rn "FROM native_apps" src`
--   -> 0 hits; the `NativeApp` model is unused), so the policy cannot blank a screen. The runtime
--   connector paths use `native_app_connections` (tenant table) and the compiled `NATIVE_APPS`
--   catalogue, not this table.
-- * The boot secret audit and the re-key pass run on the OWNER pool (`owner_db`), which is a
--   superuser and bypasses both ENABLE and FORCE exactly as before.
--
-- WHY IT BINDS: the application connects as `app_coreswiftcrm` (owns no table, no BYPASSRLS).
-- FORCE is set for symmetry with the tenant tables; the owner role (`swift`) is a superuser.
--
-- GLOBAL_TABLES in `src/db.rs` is unchanged: both tables still carry no `tenant_id`, which is what
-- that allowlist asserts. It is not an RLS exemption.

ALTER TABLE telnyx_config ENABLE ROW LEVEL SECURITY;
ALTER TABLE telnyx_config FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS telnyx_config_service_only ON telnyx_config;
CREATE POLICY telnyx_config_service_only ON telnyx_config
    USING (current_setting('app.service', true) = 'on')
    WITH CHECK (current_setting('app.service', true) = 'on');

COMMENT ON TABLE telnyx_config IS
    'Platform SMS credential slot (API key, webhook signing secret, public key). RLS limits every '
    'read and write to declared system work; tenant-scoped reads go through get_global_config, '
    'which runs in the Service scope (migrations/288).';

ALTER TABLE native_apps ENABLE ROW LEVEL SECURITY;
ALTER TABLE native_apps FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS native_apps_service_only ON native_apps;
CREATE POLICY native_apps_service_only ON native_apps
    USING (current_setting('app.service', true) = 'on')
    WITH CHECK (current_setting('app.service', true) = 'on');

COMMENT ON TABLE native_apps IS
    'Per-app connector catalogue with auth_config envelopes. No query reader in the tree: RLS is '
    'defence in depth and limits the rows to declared system work (migrations/288).';
