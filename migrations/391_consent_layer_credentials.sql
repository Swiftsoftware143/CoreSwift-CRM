-- 391_consent_layer_credentials.sql — card t_fae4f6a9 (four-door amendment, CoreSwift arm)
--
-- Per-account credentials for the shared consent / suppression / identity service
-- (service code: /opt/swift/apps/ConsentLayer, card t_bf05da70). One row per CoreSwift account
-- an operator has provisioned in the consent service. TWO credentials per account, because the
-- service enforces the two-person rule on erasure by SUBJECT (requester != approver) and the
-- role gate by credential role:
--
--   operator_token_sealed  role `operator`, subject `coreswift:<account>:operator`
--   admin_token_sealed     role `admin`,    subject `coreswift:<account>:admin`
--
-- A viewer/operator caller uses the operator credential; an admin caller uses the admin
-- credential. An erasure requested by the operator credential can therefore only be approved by
-- the admin credential, and the service itself refuses if the two were ever the same subject.
-- Both tokens are SEALED by secret_box (AES-256-GCM under the server secret + this account's id),
-- never stored in the clear; the CHECKs make the database refuse a plaintext value the way 075
-- does for provider keys.
--
-- No row = this account has no consent-layer credential, so every /api/consent/* route answers a
-- fail-closed 503 "not switched on for this account yet". The single env canary
-- (CONSENT_LAYER_TENANT_ID / CONSENT_LAYER_TOKEN) still answers for the one account it names.
CREATE TABLE IF NOT EXISTS consent_layer_credentials (
    tenant_id             uuid PRIMARY KEY REFERENCES tenants(id) ON DELETE CASCADE,
    operator_token_sealed text CHECK (operator_token_sealed IS NULL OR operator_token_sealed LIKE 'enc:v1:%'),
    admin_token_sealed    text CHECK (admin_token_sealed IS NULL OR admin_token_sealed LIKE 'enc:v1:%'),
    credential_label      text,
    created_at            timestamptz NOT NULL DEFAULT now(),
    updated_at            timestamptz NOT NULL DEFAULT now(),
    CHECK (operator_token_sealed IS NOT NULL OR admin_token_sealed IS NOT NULL)
);
