-- RLS batch 3 (ARCHITECTURE.md v1, decision 4 "tenant isolation is defence in depth").
--
-- WHY THIS TABLE: `auth_attempt_guards` keeps the sign-in / reset lock state, keyed by a HASH of the
-- account email or the caller's IP (`scope`, `key_kind`, `key_hash`). Those rows are tenant-origin
-- data: they record that a named person's account is locked, how many failures it has, and until
-- when. Measured 2026-12-11: the table is one of the 21 without `tenant_id` — it cannot carry one,
-- because a guard row exists BEFORE any tenant is resolved and the same IP bucket spans workspaces —
-- and it carried NO policy, so the app role could read all 13 rows from ANY tenant scope.
--
-- WHY THE SERVICE ARM ONLY: there is no per-tenant owner column to key on, and no tenant caller.
-- Every reference in the tree is an auth handler on a PUBLIC route (`/api/auth/login`,
-- `/forgot-password`, `/reset-password`), which `src/auth/db_scope.rs` runs in the declared Service
-- scope (`app.service = 'on'`). So the honest predicate is "declared system work only": a tenant
-- scope and the fail-closed unset scope see NOTHING, and the auth path is unaffected. Inventing a
-- tenant arm here would mean inventing an owner column that no writer sets.
--
-- WHY IT BINDS: the application connects as `app_coreswiftcrm`, which owns no table and has no
-- BYPASSRLS. FORCE is set for symmetry with the tenant tables; the owner role (`swift`) is a
-- superuser and bypasses it, so migrations and maintenance are unaffected.
--
-- GLOBAL_TABLES is unchanged: `src/db.rs` lists this table as a no-`tenant_id` table, which is still
-- true. That allowlist is about the boot gate's column requirement, not about RLS.

ALTER TABLE auth_attempt_guards ENABLE ROW LEVEL SECURITY;
ALTER TABLE auth_attempt_guards FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS auth_attempt_guards_service_only ON auth_attempt_guards;
CREATE POLICY auth_attempt_guards_service_only ON auth_attempt_guards
    USING (current_setting('app.service', true) = 'on')
    WITH CHECK (current_setting('app.service', true) = 'on');

COMMENT ON TABLE auth_attempt_guards IS
    'Sign-in / reset lock state keyed by hashed email or IP. Tenant-origin data: RLS limits every '
    'read and write to declared system work; no tenant scope can see or extend a lock (migrations/286).';
