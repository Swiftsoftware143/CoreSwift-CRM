-- 394_consent_credential_lifecycle.sql — card t_1cddfe59 (C2: per-account consent credential
-- store and issuance)
--
-- 391 created the sealed pair of consent-service credentials per account; 392 put it under the
-- tenant_isolation policy. This migration adds the LIFECYCLE columns the owner-facing surface
-- needs so a credential can be issued, rotated, retired and show its state without ever being
-- returned to a browser:
--
--   rotated_at            when the working (operator) credential was last issued/rotated
--   status                'active' | 'revoked' — only an ACTIVE row answers a consent call
--   operator_credential_id / admin_credential_id
--                         the consent service's own credential id (consent.api_credentials.id) so
--                         a rotation or a disconnect can REVOKE the replaced key at the service
--   service_tenant_id     the consent-service tenant this account's credential is bound to
--                         (from the service's whoami answer: the credential names the tenant)
--
-- CoreSwift stores ONLY the bearer tokens (sealed with secret_box as before) — the token hash
-- and every other secret stay in the consent service.
--
-- A disconnected account keeps its row (status 'revoked', both sealed columns cleared) so the
-- history is visible; the CHECK is relaxed exactly enough to allow that state and nothing else.
ALTER TABLE consent_layer_credentials
    ADD COLUMN IF NOT EXISTS rotated_at timestamptz,
    ADD COLUMN IF NOT EXISTS status text NOT NULL DEFAULT 'active',
    ADD COLUMN IF NOT EXISTS operator_credential_id uuid,
    ADD COLUMN IF NOT EXISTS admin_credential_id uuid,
    ADD COLUMN IF NOT EXISTS service_tenant_id uuid;

-- Rows written before this migration are live credentials: give them the rotation stamp their
-- own last write time stands in for.
UPDATE consent_layer_credentials
   SET rotated_at = updated_at
 WHERE rotated_at IS NULL;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'consent_layer_credentials_status_check'
           AND conrelid = 'consent_layer_credentials'::regclass
    ) THEN
        ALTER TABLE consent_layer_credentials
            ADD CONSTRAINT consent_layer_credentials_status_check
            CHECK (status IN ('active', 'revoked'));
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'consent_layer_credentials_sealed_or_revoked_check'
           AND conrelid = 'consent_layer_credentials'::regclass
    ) THEN
        ALTER TABLE consent_layer_credentials
            DROP CONSTRAINT IF EXISTS consent_layer_credentials_check;
        ALTER TABLE consent_layer_credentials
            ADD CONSTRAINT consent_layer_credentials_sealed_or_revoked_check
            CHECK (operator_bearer_sealed IS NOT NULL
                   OR admin_bearer_sealed IS NOT NULL
                   OR status = 'revoked');
    END IF;
END
$$;
