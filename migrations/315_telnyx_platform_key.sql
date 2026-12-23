-- 315_telnyx_platform_key.sql — the shared FLEET Telnyx credential lives in `provider_keys`
-- (kanban t_5fe3ab07).
--
-- WHY. `telnyx_config.api_key` was retired empty by migration 283: a global row carries no tenant
-- id, so a value there could never be sealed at rest. That left the platform SMS path with NO
-- place for the fleet account's key, so every workspace without its own key fell through to a
-- 422. The fleet key now lives where every other provider credential lives — `provider_keys`, one
-- `enc:v1:` envelope per value — under `scope = 'platform'` so a workspace's own BYOK row
-- (`scope = 'tenant'`) and the shared account's row can never be confused for one another.
--
-- TWO database-level guards:
--   * ONE platform row per provider (a partial unique index): two fleet Telnyx keys would make
--     "which account did that text leave from" unanswerable.
--   * `scope` is closed to the two values the code understands. The column was free text and any
--     caller could stamp any word into it; a misspelt 'platform' scope would silently turn the
--     fleet credential into an ordinary tenant row (or the reverse).
--
-- The platform row is owned by the platform workspace (`swiftsoftware`) because the sealing key is
-- derived from a tenant id; readers run in the declared Service scope, so no workspace can see the
-- row itself and only its own sends use the credential.

CREATE UNIQUE INDEX IF NOT EXISTS provider_keys_platform_provider_uidx
    ON provider_keys (provider)
 WHERE scope = 'platform';

ALTER TABLE provider_keys DROP CONSTRAINT IF EXISTS provider_keys_scope_check;
ALTER TABLE provider_keys
    ADD CONSTRAINT provider_keys_scope_check CHECK (scope IN ('tenant', 'platform'));
