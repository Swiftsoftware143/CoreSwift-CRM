-- 347: E-signatures (kanban t_f606caf8, Card 5)
--
--   * esign_documents — one signature request: either a quote that says "Require signature" or an
--     uploaded PDF. The document's bytes live in the private R2 bucket; this row keeps the key and
--     the SHA-256 fingerprint of the exact bytes. A document is a DRAFT until it is SENT: sending
--     locks it (status sent, fingerprint recorded) and any change needs a NEW signature request.
--     When it is signed the finished PDF (document + signing record) is stored under signed_r2_key
--     with its own fingerprint.
--   * esign_records   — the signing record, APPEND-ONLY: signer name and email, the time, the IP
--     address, the browser, the document fingerprint, the consent wording that was shown and
--     whether the box was ticked. A trigger refuses every UPDATE and every DELETE that comes from
--     the app, and the RLS policy grants SELECT and INSERT only — a record can be added to but
--     never edited or deleted. (A deleted parent document takes its records with it through the FK
--     cascade, which is how account erasure still completes.)
--   * quotes.require_signature — the "Require signature" switch on a quote (default false: a quote
--     with a plain Accept button is unchanged).
--
-- Reversible: DROP TABLE esign_records, esign_documents; DROP FUNCTION esign_records_append_only;
--             ALTER TABLE quotes DROP COLUMN require_signature;
--             DELETE FROM _sqlx_migrations WHERE version = 347.

ALTER TABLE public.quotes
    ADD COLUMN IF NOT EXISTS require_signature boolean NOT NULL DEFAULT false;

CREATE TABLE IF NOT EXISTS public.esign_documents (
    id                    uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id             uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id            uuid REFERENCES public.contacts(id) ON DELETE SET NULL,
    quote_id              uuid REFERENCES public.quotes(id) ON DELETE SET NULL,
    title                 text NOT NULL,
    source                text NOT NULL DEFAULT 'upload' CHECK (source IN ('quote', 'upload')),
    status                text NOT NULL DEFAULT 'draft'
                          CHECK (status IN ('draft', 'sent', 'signed', 'declined', 'void')),
    signer_name           text,
    signer_email          text NOT NULL,
    copy_to_email         text,
    message               text,
    due_days              integer NOT NULL DEFAULT 3 CHECK (due_days >= 1 AND due_days <= 365),
    public_code           text NOT NULL,
    original_r2_key       text NOT NULL,
    original_sha256       text NOT NULL,
    original_bytes        bigint NOT NULL DEFAULT 0,
    original_content_type text NOT NULL DEFAULT 'application/pdf',
    original_filename     text,
    fingerprint           text,
    signed_r2_key         text,
    signed_sha256         text,
    signed_bytes          bigint,
    sent_at               timestamptz,
    signed_at             timestamptz,
    declined_at           timestamptz,
    declined_reason       text,
    voided_at             timestamptz,
    created_by            uuid,
    created_at            timestamptz NOT NULL DEFAULT now(),
    updated_at            timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_esign_documents_public_code ON public.esign_documents (public_code);
CREATE INDEX IF NOT EXISTS idx_esign_documents_tenant ON public.esign_documents (tenant_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_esign_documents_tenant_status ON public.esign_documents (tenant_id, status);
CREATE INDEX IF NOT EXISTS idx_esign_documents_contact ON public.esign_documents (tenant_id, contact_id);
CREATE INDEX IF NOT EXISTS idx_esign_documents_quote ON public.esign_documents (tenant_id, quote_id);
-- ONE live signature request per quote version: re-sending the same quote answers the same request.
CREATE UNIQUE INDEX IF NOT EXISTS uq_esign_documents_quote_live
    ON public.esign_documents (quote_id) WHERE quote_id IS NOT NULL AND status <> 'void';

ALTER TABLE public.esign_documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.esign_documents FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.esign_documents;
CREATE POLICY tenant_isolation ON public.esign_documents
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.esign_records (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id         uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    document_id       uuid NOT NULL REFERENCES public.esign_documents(id) ON DELETE CASCADE,
    kind              text NOT NULL CHECK (kind IN ('sent', 'viewed', 'signed', 'declined',
                                                     'not_signed', 'void', 'note')),
    signer_name       text,
    signer_email      text,
    signed_at         timestamptz,
    ip                text,
    browser           text,
    document_sha256   text,
    signed_pdf_sha256 text,
    consent_checked   boolean NOT NULL DEFAULT false,
    consent_text      text,
    testing_only      boolean NOT NULL DEFAULT false,
    drawn             boolean NOT NULL DEFAULT false,
    detail            jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at        timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_esign_records_document ON public.esign_records (tenant_id, document_id, created_at);
-- SAME EVENT, ONE RESULT: sent / viewed / signed / declined / not_signed / void happen ONCE per
-- document, so a double press or a repeated scan never writes a second record or fires twice.
CREATE UNIQUE INDEX IF NOT EXISTS uq_esign_records_once
    ON public.esign_records (document_id, kind)
    WHERE kind IN ('sent', 'viewed', 'signed', 'declined', 'not_signed', 'void');

-- THE SIGNING RECORD IS APPEND-ONLY. An UPDATE is always refused. A DELETE is refused while the
-- parent document still exists (so the app can never erase a record); when the document itself is
-- deleted (a draft is discarded, or the account is erased) its records go with it by FK cascade.
CREATE OR REPLACE FUNCTION public.esign_records_append_only() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF EXISTS (SELECT 1 FROM public.esign_documents WHERE id = OLD.document_id) THEN
            RAISE EXCEPTION 'The signing record is append-only: it can be added to but never edited or deleted';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'The signing record is append-only: it can be added to but never edited or deleted';
END;
$$;
DROP TRIGGER IF EXISTS trg_esign_records_append_only ON public.esign_records;
CREATE TRIGGER trg_esign_records_append_only
    BEFORE UPDATE OR DELETE ON public.esign_records
    FOR EACH ROW EXECUTE FUNCTION public.esign_records_append_only();

-- The app may read and add rows — never change or remove them.
ALTER TABLE public.esign_records ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.esign_records FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation_select ON public.esign_records;
DROP POLICY IF EXISTS tenant_isolation_insert ON public.esign_records;
DROP POLICY IF EXISTS tenant_isolation ON public.esign_records;
CREATE POLICY tenant_isolation_select ON public.esign_records
    FOR SELECT
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
CREATE POLICY tenant_isolation_insert ON public.esign_records
    FOR INSERT
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
