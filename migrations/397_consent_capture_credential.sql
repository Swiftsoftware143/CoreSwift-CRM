-- 397_consent_capture_credential.sql — card t_7832c786 (CoreSwift consent layer: capture wording,
-- version and evidence on the public newsletter + lead forms).
--
-- A public form's answer is recorded at the consent service with basis `form_submission`, and the
-- service only accepts that basis from a `system_integration` credential (an operator/admin entry
-- must be `manual_with_evidence`). CoreSwift's connection (migration 391/394) held only the
-- operator and admin credentials, so it mints ONE MORE credential at connect/rotate time — role
-- `system_integration`, source_system `coreswift`, subject `coreswift:<account>:capture` — and
-- stores it sealed here. Only the public capture path speaks with it; every console / MCP / API
-- consent call keeps using the operator or admin credential.
--
-- Additive and idempotent: two nullable columns, no data rewrite.
ALTER TABLE consent_layer_credentials
    ADD COLUMN IF NOT EXISTS capture_bearer_sealed text,
    ADD COLUMN IF NOT EXISTS capture_credential_id uuid;

COMMENT ON COLUMN consent_layer_credentials.capture_bearer_sealed IS
    'The sealed bearer of the account''s system_integration credential (role system_integration, source_system coreswift) used ONLY by the public-form consent capture path (migration 397, card t_7832c786). NULL until the account is connected again.';
COMMENT ON COLUMN consent_layer_credentials.capture_credential_id IS
    'The consent service''s own credential id for the capture credential (consent.api_credentials.id), so a rotation or disconnect can revoke it at the service (migration 397, card t_7832c786).';
