-- 356 — DIGITAL DELIVERY (kanban t_134285b1, Card 6F): the paid purchase → the file.
--
-- A product can carry a digital deliverable: one or more files held PRIVATELY in the app's R2
-- bucket, or a link (the next step). After the processor confirms the payment (the signed webhook,
-- never the browser's return page) a paid invoice that carries such a product gets a per-purchase
-- access code; the buyer's thank-you page and the receipt email both carry the same private
-- address `/d/<access code>`. Nothing is public: every file is served only through a short-lived,
-- per-purchase signed link minted on that page.
--
--   * `product_deliveries`  — the switch and the words for ONE product: deliver or not, whether the
--     files sit behind the private download page or are listed on the thank-you page as well, and
--     the "what happens next" sentence the buyer reads.
--   * `product_delivery_files` — the deliverables of that product: a PRIVATE R2 object
--     (`kind='file'`, the key is never a public URL) or a next-step link (`kind='link'`).
--   * `delivery_access`     — ONE row per paid invoice (`uq_delivery_access_invoice`): the long
--     random per-purchase code (`access_code`), the status (active / revoked), the one-time claim
--     that sent the receipt email, and the revoke record. Released on a full refund; a partial
--     refund keeps it unless the seller revokes it.
--   * `delivery_downloads`  — every download click (who, which file, when).
--
-- Idempotent: safe on a re-run.

CREATE TABLE IF NOT EXISTS public.product_deliveries (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    product_id  uuid NOT NULL REFERENCES public.products(id) ON DELETE CASCADE,
    -- The switch: a paid invoice carrying this product creates download access when true.
    enabled     boolean NOT NULL DEFAULT true,
    -- true = the buyer must open their private download page (`/d/<code>`) to reach the files;
    -- false = the files are also listed right on the thank-you page (still per-purchase links).
    gate_page   boolean NOT NULL DEFAULT true,
    -- "What happens next" — the sentence the buyer reads under their downloads (optional).
    next_step   text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_product_deliveries_product
    ON public.product_deliveries (tenant_id, product_id);
CREATE INDEX IF NOT EXISTS idx_product_deliveries_id
    ON public.product_deliveries (product_id);

CREATE TABLE IF NOT EXISTS public.product_delivery_files (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    delivery_id  uuid NOT NULL REFERENCES public.product_deliveries(id) ON DELETE CASCADE,
    position     integer NOT NULL DEFAULT 0,
    title        text NOT NULL,
    kind         text NOT NULL CHECK (kind IN ('file', 'link')),
    -- kind = 'file': the PRIVATE object key in the app's own bucket (never a public URL).
    r2_key       text,
    file_name    text,
    content_type text,
    byte_size    bigint,
    -- kind = 'link': the next-step address the buyer is sent to.
    url          text,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT product_delivery_files_title_shape
        CHECK (char_length(btrim(title)) BETWEEN 1 AND 160),
    CONSTRAINT product_delivery_files_kind_shape CHECK (
        (kind = 'file' AND r2_key IS NOT NULL AND byte_size > 0 AND url IS NULL)
     OR (kind = 'link' AND url IS NOT NULL AND r2_key IS NULL AND byte_size IS NULL)
    )
);
CREATE INDEX IF NOT EXISTS idx_product_delivery_files_delivery
    ON public.product_delivery_files (tenant_id, delivery_id, position);
CREATE INDEX IF NOT EXISTS idx_product_delivery_files_fk
    ON public.product_delivery_files (delivery_id);

CREATE TABLE IF NOT EXISTS public.delivery_access (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    invoice_id      uuid NOT NULL REFERENCES public.invoices(id) ON DELETE CASCADE,
    contact_id      uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    -- The per-purchase credential: 96 hex chars from three random UUIDs. It is never derived from
    -- the invoice, the contact or the product, so nothing about the buyer can be guessed.
    access_code     text NOT NULL,
    status          text NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'revoked')),
    revoked_at      timestamptz,
    revoked_reason  text,
    revoked_by      uuid,
    -- The ONE receipt email that carried the download link (claimed with a conditional UPDATE, so
    -- a repeated webhook or a double-tapped Pay never sends a second one).
    receipt_sent_at timestamptz,
    -- When the buyer last opened their private download page.
    last_access_at  timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT delivery_access_code_shape CHECK (access_code ~ '^[0-9a-f]{64,96}$')
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_delivery_access_code
    ON public.delivery_access (access_code);
CREATE UNIQUE INDEX IF NOT EXISTS uq_delivery_access_invoice
    ON public.delivery_access (tenant_id, invoice_id);
CREATE INDEX IF NOT EXISTS idx_delivery_access_tenant
    ON public.delivery_access (tenant_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_delivery_access_invoice_fk
    ON public.delivery_access (invoice_id);
CREATE INDEX IF NOT EXISTS idx_delivery_access_contact_fk
    ON public.delivery_access (contact_id);

CREATE TABLE IF NOT EXISTS public.delivery_downloads (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    access_id   uuid NOT NULL REFERENCES public.delivery_access(id) ON DELETE CASCADE,
    file_id     uuid,
    title       text NOT NULL,
    kind        text NOT NULL CHECK (kind IN ('file', 'link')),
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_delivery_downloads_access
    ON public.delivery_downloads (tenant_id, access_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_delivery_downloads_access_fk
    ON public.delivery_downloads (access_id);

-- Forced row-level security, the standard tenant_isolation policy (migrations 294 / 300 / 353).
ALTER TABLE public.product_deliveries ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.product_deliveries FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.product_deliveries;
CREATE POLICY tenant_isolation ON public.product_deliveries
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.product_delivery_files ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.product_delivery_files FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.product_delivery_files;
CREATE POLICY tenant_isolation ON public.product_delivery_files
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.delivery_access ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.delivery_access FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.delivery_access;
CREATE POLICY tenant_isolation ON public.delivery_access
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.delivery_downloads ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.delivery_downloads FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.delivery_downloads;
CREATE POLICY tenant_isolation ON public.delivery_downloads
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.delivery_access IS
    'One paid invoice''s digital-delivery access: the long random per-purchase code printed on the '
    'thank-you page and in the receipt email, the active/revoked status (a full refund revokes), '
    'and the one-time receipt-email claim. Migration 356 (kanban t_134285b1, Card 6F).';
COMMENT ON TABLE public.product_deliveries IS
    'Digital delivery for one product: the switch, whether the files sit behind the private '
    'download page, and the "what happens next" sentence the buyer reads. Migration 356.';
COMMENT ON TABLE public.product_delivery_files IS
    'The deliverables of one product: a PRIVATE R2 object (r2_key, never a public URL) or a '
    'next-step link (url). Migration 356.';
COMMENT ON TABLE public.delivery_downloads IS
    'Every download click on a per-purchase delivery link: which file, which purchase, when. '
    'Migration 356.';
