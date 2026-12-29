-- 348: Invoices and payments (kanban t_b921e0e6, Card 6)
--
--   * invoices         — one invoice: number (INV-1001), contact, optional deal/quote, line item
--                        totals calculated by the server in cents, deposit, due date, status
--                        (draft → sent → viewed → partly_paid → paid | overdue | void | refunded),
--                        the public pay-page code, and the money columns paid_cents / refunded_cents.
--   * invoice_items    — the line items of one invoice (product reference or free line).
--   * invoice_payments — every money movement against an invoice: the processor charge (pending →
--                        succeeded | failed | expired), a recorded cash/cheque payment, or a refund.
--                        ONE pending charge per invoice (partial unique index): pressing Pay twice
--                        reuses the same charge instead of creating a second one. The processor's
--                        own handles are unique per provider so a repeat webhook cannot record
--                        the same payment twice.
--   * invoice_events   — what happened to an invoice (created, sent, viewed, payment, partly_paid,
--                        paid, overdue, void, refunded, note). Unique once-index: sent/viewed/paid/
--                        void happen once per invoice; overdue once per invoice per automation rule.
--   * payment_links    — a shareable checkout link (David addition 1 + 2): code (64 hex), product
--                        or custom label + amount, checkout_steps 1..3, address_mode off|optional|
--                        required, expiry, max_uses, active switch, and the link's own attribution
--                        (utm_source / utm_medium / utm_campaign / page_label). A paid link creates
--                        an invoice + payment + purchase so revenue is counted once.
-- Also: purchases gains checkout_steps and payment_link_id, and its source check accepts 'invoice'
-- (the one row per invoice that feeds the revenue report).
--
-- Reversible: DROP TABLE invoice_events, invoice_payments, invoice_items, invoices, payment_links;
-- ALTER TABLE purchases DROP COLUMN checkout_steps, DROP COLUMN payment_link_id; restore the
-- purchases_source_check without 'invoice'; DELETE FROM _sqlx_migrations WHERE version = 348.

CREATE TABLE IF NOT EXISTS public.invoices (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id      uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    deal_id         uuid REFERENCES public.opportunities(id) ON DELETE SET NULL,
    quote_id        uuid REFERENCES public.quotes(id) ON DELETE SET NULL,
    payment_link_id uuid,
    invoice_number  text NOT NULL,
    status          text NOT NULL DEFAULT 'draft'
                    CHECK (status IN ('draft', 'sent', 'viewed', 'partly_paid', 'paid',
                                      'overdue', 'void', 'refunded')),
    source          text NOT NULL DEFAULT 'manual'
                    CHECK (source IN ('manual', 'quote', 'payment_link')),
    currency        text NOT NULL DEFAULT 'USD',
    discount_cents  bigint NOT NULL DEFAULT 0 CHECK (discount_cents >= 0),
    tax_rate_bp     integer NOT NULL DEFAULT 0 CHECK (tax_rate_bp >= 0),
    subtotal_cents  bigint NOT NULL DEFAULT 0,
    tax_cents       bigint NOT NULL DEFAULT 0,
    total_cents     bigint NOT NULL DEFAULT 0,
    deposit_cents   bigint NOT NULL DEFAULT 0 CHECK (deposit_cents >= 0),
    paid_cents      bigint NOT NULL DEFAULT 0 CHECK (paid_cents >= 0),
    refunded_cents  bigint NOT NULL DEFAULT 0 CHECK (refunded_cents >= 0),
    notes           text,
    terms           text,
    public_code     text NOT NULL,
    due_date        date NOT NULL,
    sent_at         timestamptz,
    viewed_at       timestamptz,
    paid_at         timestamptz,
    voided_at       timestamptz,
    void_reason     text,
    created_by      uuid,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_invoices_tenant ON public.invoices (tenant_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_invoices_tenant_status ON public.invoices (tenant_id, status);
CREATE INDEX IF NOT EXISTS idx_invoices_contact ON public.invoices (tenant_id, contact_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_invoices_public_code ON public.invoices (public_code);
CREATE UNIQUE INDEX IF NOT EXISTS uq_invoices_number ON public.invoices (tenant_id, invoice_number);

ALTER TABLE public.invoices ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.invoices FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.invoices;
CREATE POLICY tenant_isolation ON public.invoices
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.invoice_items (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    invoice_id       uuid NOT NULL REFERENCES public.invoices(id) ON DELETE CASCADE,
    position         integer NOT NULL DEFAULT 0,
    product_id       uuid REFERENCES public.products(id) ON DELETE SET NULL,
    name             text NOT NULL,
    description      text,
    quantity_milli   bigint NOT NULL DEFAULT 1000 CHECK (quantity_milli > 0),
    unit_price_cents bigint NOT NULL DEFAULT 0 CHECK (unit_price_cents >= 0),
    line_total_cents bigint NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_invoice_items_invoice ON public.invoice_items (invoice_id, position);

ALTER TABLE public.invoice_items ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.invoice_items FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.invoice_items;
CREATE POLICY tenant_isolation ON public.invoice_items
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.invoice_payments (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id           uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    invoice_id          uuid NOT NULL REFERENCES public.invoices(id) ON DELETE CASCADE,
    amount_cents        bigint NOT NULL CHECK (amount_cents > 0),
    currency            text NOT NULL DEFAULT 'USD',
    kind                text NOT NULL DEFAULT 'processor'
                        CHECK (kind IN ('processor', 'cash', 'cheque', 'other')),
    provider            text,
    provider_session_id text,
    provider_txn_id     text,
    status              text NOT NULL DEFAULT 'pending'
                        CHECK (status IN ('pending', 'succeeded', 'failed', 'expired', 'refunded')),
    refunded_cents      bigint NOT NULL DEFAULT 0 CHECK (refunded_cents >= 0),
    -- The processor's hosted page URL while the charge is pending: a second press of Pay answers
    -- this same row and this same page instead of creating a second charge.
    hosted_url          text,
    paid_at             timestamptz,
    note                text,
    recorded_by         uuid,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_invoice_payments_invoice ON public.invoice_payments (tenant_id, invoice_id, created_at DESC);
-- ONE open charge per invoice: a double press of Pay reuses this row's hosted page instead of
-- creating a second charge.
CREATE UNIQUE INDEX IF NOT EXISTS uq_invoice_payments_one_pending
    ON public.invoice_payments (invoice_id) WHERE status = 'pending';
-- The processor's own session id is unique per provider: a repeated event can never record the
-- same payment twice.
CREATE UNIQUE INDEX IF NOT EXISTS uq_invoice_payments_provider_session
    ON public.invoice_payments (provider, provider_session_id)
    WHERE provider_session_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_invoice_payments_provider_txn
    ON public.invoice_payments (provider, provider_txn_id)
    WHERE provider_txn_id IS NOT NULL;

ALTER TABLE public.invoice_payments ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.invoice_payments FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.invoice_payments;
CREATE POLICY tenant_isolation ON public.invoice_payments
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.invoice_events (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    invoice_id  uuid NOT NULL REFERENCES public.invoices(id) ON DELETE CASCADE,
    kind        text NOT NULL CHECK (kind IN ('created', 'sent', 'viewed', 'payment', 'partly_paid',
                                              'paid', 'overdue', 'void', 'refund', 'note')),
    message     text,
    actor_name  text,
    detail      jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_invoice_events_invoice ON public.invoice_events (tenant_id, invoice_id, created_at);
-- SAME EVENT, ONE RESULT: sent / viewed / paid / void happen once per invoice; overdue once per
-- invoice per automation rule; a payment event once per payment row.
CREATE UNIQUE INDEX IF NOT EXISTS uq_invoice_events_once
    ON public.invoice_events (invoice_id, kind,
                              COALESCE(detail->>'rule_id', ''),
                              COALESCE(detail->>'payment_id', ''))
    WHERE kind IN ('sent', 'viewed', 'paid', 'void', 'overdue', 'payment');

ALTER TABLE public.invoice_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.invoice_events FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.invoice_events;
CREATE POLICY tenant_isolation ON public.invoice_events
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.payment_links (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id      uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    code           text NOT NULL,
    label          text NOT NULL,
    description    text,
    product_id     uuid REFERENCES public.products(id) ON DELETE SET NULL,
    amount_cents   bigint NOT NULL CHECK (amount_cents > 0),
    currency       text NOT NULL DEFAULT 'USD',
    checkout_steps smallint NOT NULL DEFAULT 1 CHECK (checkout_steps BETWEEN 1 AND 3),
    address_mode   text NOT NULL DEFAULT 'off' CHECK (address_mode IN ('off', 'optional', 'required')),
    expires_at     timestamptz,
    max_uses       integer CHECK (max_uses IS NULL OR max_uses > 0),
    uses_count     integer NOT NULL DEFAULT 0 CHECK (uses_count >= 0),
    is_active      boolean NOT NULL DEFAULT true,
    utm_source     text,
    utm_medium     text,
    utm_campaign   text,
    page_label     text,
    created_by     uuid,
    created_at     timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_payment_links_code ON public.payment_links (code);
CREATE INDEX IF NOT EXISTS idx_payment_links_tenant ON public.payment_links (tenant_id, created_at DESC);

ALTER TABLE public.payment_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.payment_links FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.payment_links;
CREATE POLICY tenant_isolation ON public.payment_links
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- The purchases ledger: the step count a paid link recorded, the link itself, and the 'invoice'
-- source that carries an invoice's money into the revenue report.
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS checkout_steps smallint;
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS payment_link_id uuid
    REFERENCES public.payment_links(id) ON DELETE SET NULL;
ALTER TABLE public.purchases DROP CONSTRAINT IF EXISTS purchases_source_check;
ALTER TABLE public.purchases ADD CONSTRAINT purchases_source_check
    CHECK (source = ANY (ARRAY['manual'::text, 'booking'::text, 'deal'::text,
                               'subscription'::text, 'import'::text, 'directory'::text,
                               'integration'::text, 'invoice'::text]));
