-- 303 — the per-account LEGAL LIBRARY (David fleet standard, 2026-12-15; bus seq 6104).
--
-- A workspace stores its legal text ONCE here: campaign rules / terms, privacy policy, reward
-- terms and the contact / acknowledgement line. Every campaign, reward or lead-capture form
-- INHERITS the account default; an item carries its own override ONLY when the owner explicitly
-- overrides it, and editing the default updates every item still pointing at it.
--
--   * `legal_documents` is keyed `(tenant_id, doc_key)`; `doc_key` is free text so a new kind of
--     document needs no enum migration.
--   * `prequal_forms.legal_overrides` and `email_campaigns.legal_overrides` are NULL for every
--     item that follows the account default — a default is never copied into the item row.
--     An override is a jsonb object `{ "<doc_key>": { "title"?, "body", "ack_line"? } }`.
--   * Tenant table under the standard tenant_isolation policy (ENABLE + FORCE row-level security).
--
-- Idempotent: safe on a re-run and on an install where the columns already exist.

CREATE TABLE IF NOT EXISTS public.legal_documents (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    doc_key      text NOT NULL,
    title        text NOT NULL DEFAULT '',
    body         text NOT NULL DEFAULT '',
    ack_line     text,
    is_published boolean NOT NULL DEFAULT true,
    version      integer NOT NULL DEFAULT 1,
    updated_by   uuid REFERENCES users(id) ON DELETE SET NULL,
    updated_at   timestamptz NOT NULL DEFAULT now(),
    created_at   timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT legal_documents_tenant_doc_key UNIQUE (tenant_id, doc_key),
    CONSTRAINT legal_documents_doc_key_shape CHECK (doc_key ~ '^[a-z][a-z0-9_]{1,63}$')
);

CREATE INDEX IF NOT EXISTS idx_legal_documents_tenant ON public.legal_documents (tenant_id);

ALTER TABLE public.prequal_forms ADD COLUMN IF NOT EXISTS legal_overrides jsonb;
ALTER TABLE public.email_campaigns ADD COLUMN IF NOT EXISTS legal_overrides jsonb;

COMMENT ON COLUMN public.prequal_forms.legal_overrides IS
    'NULL = this form follows the account legal library. An object keyed by doc_key holds only the documents explicitly overridden for this form (fleet legal library standard, migrations/303).';
COMMENT ON COLUMN public.email_campaigns.legal_overrides IS
    'NULL = this campaign follows the account legal library. An object keyed by doc_key holds only the documents explicitly overridden for this campaign (fleet legal library standard, migrations/303).';

ALTER TABLE public.legal_documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.legal_documents FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.legal_documents;
CREATE POLICY tenant_isolation ON public.legal_documents
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.legal_documents IS
    'Per-account legal library: one row per (workspace, doc_key) with title, body, acknowledgement line and version. Campaigns, rewards and lead-capture forms inherit the account default (override column NULL) unless an item explicitly overrides it. Tenant table under the standard tenant_isolation policy (migrations/303).';
