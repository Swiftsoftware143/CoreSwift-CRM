-- 353_checkout_offers.sql — order bumps and one-click upsells on the checkout
-- (kanban t_2cfbb71f, Card 6C).
--
-- Two tables, both owned by ONE workspace and both under forced row-level security:
--   checkout_offers          — an optional extra offered on a payment link's checkout: a BUMP
--                              (a tick-box on the pay step, added to the same charge) or an
--                              UPSELL (a one-click offer shown AFTER the payment succeeded).
--                              Each carries its own copy (title, description, button label,
--                              decline label) and its own price; a link may have several.
--   checkout_offer_decisions — one row per offer per original invoice. A bump is 'accepted'
--                              when the invoice it was ticked on is paid. An upsell is 'pending'
--                              while a normal pay page for it is open, 'accepted' when it was
--                              charged (one-click) or its pay page was paid, 'declined' when the
--                              buyer said no. The unique index makes the buyer's second tap
--                              (and any retry) find the first row: ONE charge per offer.
--
-- The accepted offer is money of its own: its OWN purchase row in the revenue ledger, tied to
-- the buyer and to the original purchase (purchases.parent_purchase_id), so revenue counts the
-- original sale and each offer exactly once. An upsell carries its own invoice (and therefore
-- its own payment and its own refund path); a bump's money is inside the original invoice's one
-- payment and its refund path is its decision row's refunded_cents.
--
-- No card data lives here: invoice_payments.vault_id is the processor's own handle for the card
-- the buyer already used (NMI customer vault), written by the processor's answer to the sale —
-- a one-click upsell asks the processor to charge that handle and never re-enters a card.

CREATE TABLE IF NOT EXISTS public.checkout_offers (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    payment_link_id uuid NOT NULL REFERENCES public.payment_links(id) ON DELETE CASCADE,
    kind            text NOT NULL CHECK (kind IN ('bump', 'upsell')),
    product_id      uuid,
    title           text NOT NULL,
    description     text,
    price_cents     bigint NOT NULL CHECK (price_cents > 0),
    button_label    text,
    decline_label   text,
    position        integer NOT NULL DEFAULT 0,
    is_active       boolean NOT NULL DEFAULT true,
    created_by      uuid,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_checkout_offers_link
    ON public.checkout_offers (tenant_id, payment_link_id, kind, position);

ALTER TABLE public.checkout_offers ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.checkout_offers FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.checkout_offers;
CREATE POLICY tenant_isolation ON public.checkout_offers
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.checkout_offer_decisions (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id           uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    offer_id            uuid NOT NULL REFERENCES public.checkout_offers(id) ON DELETE CASCADE,
    offer_kind          text NOT NULL CHECK (offer_kind IN ('bump', 'upsell')),
    original_invoice_id uuid NOT NULL REFERENCES public.invoices(id) ON DELETE CASCADE,
    contact_id          uuid,
    state               text NOT NULL CHECK (state IN ('pending', 'accepted', 'declined')),
    title               text NOT NULL,
    price_cents         bigint NOT NULL CHECK (price_cents > 0),
    refunded_cents      bigint NOT NULL DEFAULT 0 CHECK (refunded_cents >= 0),
    charge_invoice_id   uuid,
    purchase_id         uuid,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now()
);
-- ONE decision per offer per original purchase: a double tap finds this row, never a second charge.
CREATE UNIQUE INDEX IF NOT EXISTS uq_checkout_offer_decisions_once
    ON public.checkout_offer_decisions (tenant_id, offer_id, original_invoice_id);
CREATE INDEX IF NOT EXISTS idx_checkout_offer_decisions_invoice
    ON public.checkout_offer_decisions (tenant_id, original_invoice_id);

ALTER TABLE public.checkout_offer_decisions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.checkout_offer_decisions FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.checkout_offer_decisions;
CREATE POLICY tenant_isolation ON public.checkout_offer_decisions
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- A bump line on the invoice names the offer it came from (a bump is never edited into a base line).
ALTER TABLE public.invoice_items ADD COLUMN IF NOT EXISTS checkout_offer_id uuid;
-- An upsell's own invoice points back at the original invoice and at the offer it sells.
ALTER TABLE public.invoices ADD COLUMN IF NOT EXISTS checkout_offer_id uuid;
ALTER TABLE public.invoices ADD COLUMN IF NOT EXISTS parent_invoice_id uuid;
-- The purchases ledger: an offer purchase is its own row tied to the original purchase.
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS parent_purchase_id uuid;
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS checkout_offer_id uuid;
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS offer_kind text
    CHECK (offer_kind IS NULL OR offer_kind IN ('bump', 'upsell'));
-- The processor's handle for the card the buyer already used (no card data ever).
ALTER TABLE public.invoice_payments ADD COLUMN IF NOT EXISTS vault_id text;
