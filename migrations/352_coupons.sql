-- 352_coupons.sql — discount codes for payment links and invoices (kanban t_c90937c7, Card 6B).
--
-- Two tables, both owned by ONE workspace and both under forced row-level security:
--   coupons            — a discount code: percent off or a fixed amount, optional product
--                        restriction, a total use limit, a per-buyer limit, an expiry date and
--                        an active switch. The code is stored upper-cased and is unique INSIDE
--                        one workspace only, so two accounts can both own SAVE20.
--   coupon_redemptions — one row per invoice a code was applied to. It is 'reserved' when the
--                        code is applied (checkout started / draft invoice saved), 'redeemed'
--                        when the invoice is paid in full, 'refunded' when the purchase is fully
--                        refunded (which gives the use back) and 'released' when a draft is
--                        deleted or the invoice voided. One code per invoice.
--
-- The usage counter on coupons.used_count is only ever moved while the transaction holds the
-- coupon row lock (SELECT ... FOR UPDATE), so two buyers racing the last use of a 10-use code
-- cannot both get it: the second waits on the lock, reads the new count and is refused.
--
-- The discount is also written onto the invoice (discount_cents + coupon_id/coupon_code) and
-- onto the purchase row (discount_cents, pre_discount_cents, coupon_code) so the revenue
-- report counts the money actually taken, never the list price.

CREATE TABLE IF NOT EXISTS public.coupons (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id           uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    code                text NOT NULL,
    description         text,
    kind                text NOT NULL CHECK (kind IN ('percent', 'amount')),
    percent_bp          integer CHECK (percent_bp IS NULL OR (percent_bp BETWEEN 1 AND 9900)),
    amount_cents        bigint CHECK (amount_cents IS NULL OR amount_cents > 0),
    product_id          uuid REFERENCES public.products(id) ON DELETE SET NULL,
    currency            text NOT NULL DEFAULT 'USD',
    max_uses            integer CHECK (max_uses IS NULL OR max_uses > 0),
    max_uses_per_buyer  integer CHECK (max_uses_per_buyer IS NULL OR max_uses_per_buyer > 0),
    used_count          integer NOT NULL DEFAULT 0 CHECK (used_count >= 0),
    expires_at          timestamptz,
    is_active           boolean NOT NULL DEFAULT true,
    created_by          uuid,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT coupons_kind_shape CHECK (
        (kind = 'percent' AND percent_bp IS NOT NULL AND amount_cents IS NULL)
     OR (kind = 'amount'  AND amount_cents IS NOT NULL AND percent_bp IS NULL)
    )
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_coupons_code ON public.coupons (tenant_id, code);
CREATE INDEX IF NOT EXISTS idx_coupons_tenant ON public.coupons (tenant_id, created_at DESC);

ALTER TABLE public.coupons ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.coupons FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.coupons;
CREATE POLICY tenant_isolation ON public.coupons
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.coupon_redemptions (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id           uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    coupon_id           uuid NOT NULL REFERENCES public.coupons(id) ON DELETE CASCADE,
    invoice_id          uuid NOT NULL REFERENCES public.invoices(id) ON DELETE CASCADE,
    contact_id          uuid REFERENCES public.contacts(id) ON DELETE SET NULL,
    buyer_email         text NOT NULL DEFAULT '',
    code                text NOT NULL,
    status              text NOT NULL DEFAULT 'reserved'
                        CHECK (status IN ('reserved', 'redeemed', 'refunded', 'released')),
    discount_cents      bigint NOT NULL DEFAULT 0 CHECK (discount_cents >= 0),
    pre_discount_cents  bigint NOT NULL DEFAULT 0 CHECK (pre_discount_cents >= 0),
    total_cents         bigint NOT NULL DEFAULT 0 CHECK (total_cents >= 0),
    reserved_at         timestamptz NOT NULL DEFAULT now(),
    redeemed_at         timestamptz,
    refunded_at         timestamptz,
    released_at         timestamptz,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now()
);
-- One code per invoice, and the index that answers "is this invoice's code already rescued?".
CREATE UNIQUE INDEX IF NOT EXISTS uq_coupon_redemptions_invoice
    ON public.coupon_redemptions (invoice_id);
-- The per-buyer limit lookup (this buyer's live uses of this code).
CREATE INDEX IF NOT EXISTS idx_coupon_redemptions_buyer
    ON public.coupon_redemptions (tenant_id, coupon_id, buyer_email);

ALTER TABLE public.coupon_redemptions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.coupon_redemptions FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.coupon_redemptions;
CREATE POLICY tenant_isolation ON public.coupon_redemptions
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- The code an invoice (or a payment-link checkout) was discounted by. coupon_id carries no FK,
-- the same way invoices.payment_link_id does not: a code is never deleted once it has been used.
ALTER TABLE public.invoices ADD COLUMN IF NOT EXISTS coupon_id uuid;
ALTER TABLE public.invoices ADD COLUMN IF NOT EXISTS coupon_code text;

-- The purchase row keeps the discount as money: amount_cents is what was actually taken,
-- pre_discount_cents is the list total before the code, discount_cents is the amount off.
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS coupon_id uuid;
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS coupon_code text;
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS discount_cents bigint NOT NULL DEFAULT 0;
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS pre_discount_cents bigint;
