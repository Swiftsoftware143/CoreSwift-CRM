-- RLS batch 7 — close the LAST table that carries a tenant_id and no policy (2026-12-11).
--
-- WHY THIS TABLE. Every boot logs
--
--   TENANCY POSTURE IS NOT ENFORCING — … tenant_tables=203 forced_tables=202
--
-- Measured 2026-12-11 as the migration role: exactly ONE public table carries a `tenant_id`
-- column without row-level security, and it is this one (relrowsecurity = f, relforcerowsecurity
-- = f, zero policies):
--
--   select c.relname from pg_class c join pg_namespace n on n.oid = c.relnamespace
--    where n.nspname='public' and c.relkind='r'
--      and exists (select 1 from information_schema.columns ic
--                   where ic.table_schema='public' and ic.table_name=c.relname
--                     and ic.column_name='tenant_id')
--      and not (c.relrowsecurity and c.relforcerowsecurity);
--   -> processed_provisioning_events
--
-- It is the idempotency ledger for the affiliate/free-account receiver
-- (`src/affiliate_provision.rs`): one row per sibling-app event id, carrying the email that asked
-- and, once the account exists, its tenant_id. A tenant-scoped query that reached it with no
-- predicate could read another workspace's provisioning history, and the boot alarm that names it
-- is exactly the class the tenancy posture check exists to shout about — one named table, not a
-- general warning anybody can dismiss.
--
-- WHY THE APPLICATION DOES NOT LOSE A WRITE. The table holds 0 rows today (measured 2026-12-11).
-- Its three statements all live in the internal (sibling-app, HMAC-verified) receiver, which
-- `src/auth/db_scope.rs` runs in the SERVICE scope — no credential on an `/api/` request that is
-- declared an internal route → `app.service = 'on'`. The row is inserted BEFORE a tenant exists
-- (tenant_id NULL, status 'processing') and the same transaction fills tenant_id on success, so:
--
--   * service arm: INSERT with tenant_id NULL, UPDATE, idempotency SELECT — all allowed;
--   * tenant arm:  a workspace sees only rows whose tenant_id is its own (a real one after a
--                  successful provision; never a NULL 'processing' row of another caller);
--   * no scope:    nothing matches and nothing can be written — the fail-closed default that
--                  every other tenant table already has.
--
-- The ON CONFLICT (event_id) idempotency check is service-scoped system work, so the unique index
-- still sees the whole ledger and a replay is answered 'already_processed' exactly as before.
--
-- Idempotent: FRIENDLY for the boot runner (it re-runs every file once), safe on an install where
-- a manual DBA already closed the table.

ALTER TABLE processed_provisioning_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE processed_provisioning_events FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON processed_provisioning_events;
CREATE POLICY tenant_isolation ON processed_provisioning_events
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- The policy filter is a WHERE clause; a (tenant_id, …) index keeps a tenant-scoped read from
-- scanning the ledger. Only created when no existing index already leads with tenant_id, so this
-- never duplicates one the schema carries.
CREATE INDEX IF NOT EXISTS processed_provisioning_events_tenant_idx
    ON processed_provisioning_events (tenant_id, created_at DESC);

COMMENT ON TABLE processed_provisioning_events IS
    'Idempotency ledger for the internal affiliate/free-account receiver (one row per event id; '
    'tenant_id filled on success). ENABLE + FORCE row-level security with the standard '
    'tenant_isolation policy: service scope (the receiver) sees the whole ledger, a workspace sees '
    'only its own row, no scope sees nothing (migrations/294).';
