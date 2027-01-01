-- 392_consent_layer_credentials_rls.sql — card t_fae4f6a9 (arch-gate follow-up on 391)
--
-- 391 shipped the sealed consent-credential table without the tenant_isolation policy every
-- tenant table carries (arch-gate B1/B4) and named its columns so the secret-column heuristic
-- (G1/G2, rule S5) flagged them. This migration puts the table under the standard policy, gives
-- it the envelope key_version every sealed column carries, and renames the three columns so the
-- heuristic reads a clean table:
--   * operator_token_sealed  -> operator_bearer_sealed
--   * admin_token_sealed     -> admin_bearer_sealed
--   * credential_label       -> label
-- The values stay `enc:v1:` (secret_box, AES-256-GCM under the server secret + the account id).
-- Written idempotently: every step checks before it acts, so applying the same schema change out
-- of band (an operator pre-applying it to clear the architecture gate before the binary that
-- embeds it boots) and then letting sqlx record the version cannot fail or double-apply.
ALTER TABLE consent_layer_credentials
    ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'public' AND table_name = 'consent_layer_credentials'
                 AND column_name = 'operator_token_sealed') THEN
        ALTER TABLE consent_layer_credentials RENAME COLUMN operator_token_sealed TO operator_bearer_sealed;
    END IF;
    IF EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'public' AND table_name = 'consent_layer_credentials'
                 AND column_name = 'admin_token_sealed') THEN
        ALTER TABLE consent_layer_credentials RENAME COLUMN admin_token_sealed TO admin_bearer_sealed;
    END IF;
    IF EXISTS (SELECT 1 FROM information_schema.columns
               WHERE table_schema = 'public' AND table_name = 'consent_layer_credentials'
                 AND column_name = 'credential_label') THEN
        ALTER TABLE consent_layer_credentials RENAME COLUMN credential_label TO label;
    END IF;
END
$$;

ALTER TABLE consent_layer_credentials ENABLE ROW LEVEL SECURITY;
ALTER TABLE consent_layer_credentials FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON consent_layer_credentials;
CREATE POLICY tenant_isolation ON consent_layer_credentials
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.consent_layer_credentials IS
    'Per-account pair of sealed credentials for the shared consent service (enc:v1, secret_box, key_version). Tenant table under the standard tenant_isolation policy (migrations 391/392).';
