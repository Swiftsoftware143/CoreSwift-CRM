-- 283_provider_secrets_guards.sql
--
-- The companion credentials on a provider slot, and the retired global Telnyx key slot, are now
-- refused by the DATABASE when they hold a plaintext value (audit 2026-12-10, proposal D).
--
-- Measured on the live store before this migration:
--   provider_keys.secrets  jsonb, 7 rows — 5 hold sealed companions, 2 are empty, 0 plaintext.
--     The only writer is provider_keys::merge_secrets, which seals every value it accepts; but the
--     column had no database guard, so any future INSERT/UPDATE (a repair script, a new handler)
--     could put a live customer credential in the clear and nothing would notice.
--   telnyx_config.api_key  a GLOBAL config row: it has no tenant id, so a non-empty value can never
--     be sealed (the app's own secret audit reports one as a finding). It holds NULL today and no
--     writer exists — the column is de facto retired behind telnyx_config.public_key.
--
-- Shapes, and why:
--   * secrets must be a JSON object whose values are all either "" or 'enc:v1:...'. A CHECK
--     constraint cannot contain a subquery, so the predicate uses jsonb_path_exists (IMMUTABLE),
--     which also rejects non-string values: a number or nested object on a secret field is a
--     mistake, not a credential.
--   * telnyx_config.api_key must be NULL or "". The safe state for a global slot is EMPTY; a value
--     here would have to be plaintext, which is exactly what the fleet standard forbids. The
--     Telnyx panel writes public_key, and a tenant's own key belongs in provider_keys.
--
-- Both constraints are added VALIDATED (no NOT VALID): the live rows already conform (measured
-- 7/7 and 1/1), so leaving them enforced from the first write is the stronger posture. The guards
-- are written idempotently so a boot re-run of this file cannot fail on a duplicate.

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'provider_keys_secrets_sealed'
    ) THEN
        ALTER TABLE provider_keys
            ADD CONSTRAINT provider_keys_secrets_sealed
            CHECK (secrets IS NULL OR (
                jsonb_typeof(secrets) = 'object'
                AND NOT jsonb_path_exists(secrets, '$.* ? (@.type() != "string")')
                AND NOT jsonb_path_exists(
                    secrets,
                    '$.* ? (@.type() == "string" && @ != "" && !(@ like_regex "^enc:v1:"))'
                )
            ));
    END IF;
END $$;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'telnyx_config_api_key_retired'
    ) THEN
        ALTER TABLE telnyx_config
            ADD CONSTRAINT telnyx_config_api_key_retired
            CHECK (api_key IS NULL OR api_key = '');
    END IF;
END $$;

COMMENT ON COLUMN provider_keys.secrets IS
    'Companion credentials, one sealed value per field (enc:v1:...). Enforced by '
    'provider_keys_secrets_sealed since migration 283: the database refuses a plaintext value.';

COMMENT ON COLUMN telnyx_config.api_key IS
    'RETIRED (migration 283). A global config row has no tenant id, so a value here could never be '
    'sealed; the safe state is empty and the database now enforces it. The Telnyx panel writes '
    'public_key; a tenant''s own key belongs in provider_keys.';
