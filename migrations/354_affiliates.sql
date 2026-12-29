-- 354_affiliates.sql — the affiliate program: tracked links, the commission ledger and payouts
-- (kanban t_7ed58583, Card 6E).
--
-- WHY. GrooveSell runs an affiliate program: a seller hands a partner a link, the partner's
-- traffic buys, the seller sees what each partner earned and pays it out. CoreSwift had no such
-- thing for its own workspaces (affiliate_attributions, migration 300, is the FLEET's partner
-- ledger, and referral_links/referrals is a customer's personal referral link — neither is a
-- per-workspace commission book). This migration adds the four tables that make one:
--
--   affiliates                — one partner of ONE workspace: a short code, a name, the contact
--                               address the self-purchase rule compares against, and the rate
--                               (percent of the money collected, or a fixed amount per sale), plus
--                               the unguessable portal token for that partner's own statement.
--   affiliate_clicks          — the touch log: every hit on /a/<code>. A touch is good for the
--                               workspace's window (default 90 days).
--   affiliate_commissions     — the ledger: ONE row per invoice (unique index), so a repeated
--                               webhook can never credit a sale twice. commission_cents is the
--                               earning on money ACTUALLY COLLECTED (paid − refunded); a refund
--                               moves the earning down and records the clawback in reversed_cents.
--                               Status: pending -> approved -> paid, plus reversed (fully clawed
--                               back) and void (refused: a self-purchase earns nothing).
--   affiliate_payouts         — one payout per mark-paid, with the reference the seller was paid
--                               by. CoreSwift records the payout; it does not move the money.
--   affiliate_program_settings — per workspace: the attribution window (days) and the minimum
--                               payout threshold. Absent row = 90 days and $50.00.
--
-- invoices.affiliate_id / affiliate_code carry the attribution the checkout was opened with, so
-- the credit is decided from the invoice itself and a later touch by another affiliate can never
-- rewrite a sale already credited.
--
-- IDEMPOTENT: CREATE … IF NOT EXISTS, ADD COLUMN IF NOT EXISTS, guarded policy rebuilds.

CREATE TABLE IF NOT EXISTS public.affiliates (
    id                      uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id               uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    -- The code the public link carries: /a/<code>. Uppercase, short, unique across the fleet so
    -- the anonymous root-level link resolves one affiliate without a workspace argument.
    code                    text NOT NULL,
    name                    text NOT NULL,
    email                   text,
    phone                   text,
    -- percent: commission_bp basis points of the money collected (1% = 100 bp);
    -- amount:  commission_amount_cents per credited sale (never more than the money collected).
    commission_kind         text NOT NULL CHECK (commission_kind IN ('percent', 'amount')),
    commission_bp           integer
        CHECK (commission_bp IS NULL OR commission_bp BETWEEN 1 AND 9000),
    commission_amount_cents bigint
        CHECK (commission_amount_cents IS NULL OR commission_amount_cents > 0),
    currency                text NOT NULL DEFAULT 'USD',
    -- Where /a/<code> sends a visitor when the link carries no ?to= of its own.
    target_url              text,
    -- The credential for the affiliate's own statement page (unguessable; never the code).
    portal_token            text NOT NULL DEFAULT replace(gen_random_uuid()::text, '-', ''),
    is_active               boolean NOT NULL DEFAULT true,
    created_by              uuid,
    created_at              timestamptz NOT NULL DEFAULT now(),
    updated_at              timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT affiliates_code_shape CHECK (code = upper(code) AND code ~ '^[A-Z0-9_-]{3,24}$'),
    CONSTRAINT affiliates_rate_shape CHECK (
        (commission_kind = 'percent' AND commission_bp IS NOT NULL
            AND commission_amount_cents IS NULL)
     OR (commission_kind = 'amount' AND commission_amount_cents IS NOT NULL
            AND commission_bp IS NULL)
    )
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_affiliates_code ON public.affiliates (lower(code));
CREATE UNIQUE INDEX IF NOT EXISTS uq_affiliates_portal_token ON public.affiliates (portal_token);
CREATE INDEX IF NOT EXISTS idx_affiliates_tenant ON public.affiliates (tenant_id, created_at DESC);

CREATE TABLE IF NOT EXISTS public.affiliate_clicks (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    affiliate_id     uuid NOT NULL REFERENCES public.affiliates(id) ON DELETE CASCADE,
    code             text NOT NULL,
    -- 'link' = a hit on /a/<code>; 'checkout' = a buyer reached the checkout carrying the code
    -- with no click inside the window (the code itself is the touch).
    source           text NOT NULL DEFAULT 'link' CHECK (source IN ('link', 'checkout')),
    target_url       text,
    user_agent_hash  text,
    clicked_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_affiliate_clicks_aff
    ON public.affiliate_clicks (tenant_id, affiliate_id, clicked_at DESC);

CREATE TABLE IF NOT EXISTS public.affiliate_commissions (
    id                      uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id               uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    affiliate_id            uuid NOT NULL REFERENCES public.affiliates(id) ON DELETE CASCADE,
    -- ONE row per invoice: the unique index is the "one credit per sale" rule as data.
    invoice_id              uuid NOT NULL REFERENCES public.invoices(id) ON DELETE CASCADE,
    contact_id              uuid,
    currency                text NOT NULL DEFAULT 'USD',
    -- The money actually collected when the commission was computed (the invoice's paid minus
    -- refunded — never the list price, never a discount the buyer did not pay).
    sale_cents              bigint NOT NULL DEFAULT 0 CHECK (sale_cents >= 0),
    commission_kind         text NOT NULL CHECK (commission_kind IN ('percent', 'amount')),
    commission_bp           integer,
    commission_amount_cents bigint,
    -- The earning on sale_cents. Falls when a refund lowers the money kept.
    commission_cents        bigint NOT NULL DEFAULT 0 CHECK (commission_cents >= 0),
    -- The part of commission_cents clawed back by refunds (commission_cents − reversed_cents is
    -- what the affiliate is still owed on this sale).
    reversed_cents          bigint NOT NULL DEFAULT 0 CHECK (reversed_cents >= 0),
    -- What a payout actually paid on this row.
    paid_cents              bigint NOT NULL DEFAULT 0 CHECK (paid_cents >= 0),
    status                  text NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'approved', 'paid', 'reversed', 'void')),
    -- Plain sentence for a voided (self-purchase) or reversed row.
    reason                  text,
    payout_id               uuid,
    approved_at             timestamptz,
    paid_at                 timestamptz,
    created_at              timestamptz NOT NULL DEFAULT now(),
    updated_at              timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT affiliate_commissions_reversed_le_earned CHECK (reversed_cents <= commission_cents)
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_affiliate_commissions_invoice
    ON public.affiliate_commissions (tenant_id, invoice_id);
CREATE INDEX IF NOT EXISTS idx_affiliate_commissions_aff
    ON public.affiliate_commissions (tenant_id, affiliate_id, status);

CREATE TABLE IF NOT EXISTS public.affiliate_payouts (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    affiliate_id     uuid NOT NULL REFERENCES public.affiliates(id) ON DELETE CASCADE,
    amount_cents     bigint NOT NULL CHECK (amount_cents > 0),
    currency         text NOT NULL DEFAULT 'USD',
    commission_count integer NOT NULL DEFAULT 0,
    -- How the money was sent (bank ref, check number, PayPal id ...). Required: a payout with no
    -- reference cannot be checked against a bank statement.
    reference        text NOT NULL,
    note             text,
    paid_at          timestamptz NOT NULL DEFAULT now(),
    created_by       uuid,
    created_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_affiliate_payouts_aff
    ON public.affiliate_payouts (tenant_id, affiliate_id, paid_at DESC);

CREATE TABLE IF NOT EXISTS public.affiliate_program_settings (
    tenant_id                uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    attribution_window_days  integer NOT NULL DEFAULT 90
        CHECK (attribution_window_days BETWEEN 1 AND 365),
    min_payout_cents         bigint NOT NULL DEFAULT 5000 CHECK (min_payout_cents >= 0),
    currency                 text NOT NULL DEFAULT 'USD',
    updated_at               timestamptz NOT NULL DEFAULT now()
);

-- The attribution the checkout carried. Set once when the invoice is created; the credit is
-- decided from the invoice, so a later touch by another affiliate never rewrites a credited sale.
ALTER TABLE public.invoices ADD COLUMN IF NOT EXISTS affiliate_id uuid;
ALTER TABLE public.invoices ADD COLUMN IF NOT EXISTS affiliate_code text;

-- Forced row-level security, the standard tenant_isolation policy (migrations 294 / 300 / 353).
ALTER TABLE public.affiliates ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.affiliates FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.affiliates;
CREATE POLICY tenant_isolation ON public.affiliates
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.affiliate_clicks ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.affiliate_clicks FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.affiliate_clicks;
CREATE POLICY tenant_isolation ON public.affiliate_clicks
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.affiliate_commissions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.affiliate_commissions FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.affiliate_commissions;
CREATE POLICY tenant_isolation ON public.affiliate_commissions
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.affiliate_payouts ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.affiliate_payouts FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.affiliate_payouts;
CREATE POLICY tenant_isolation ON public.affiliate_payouts
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.affiliate_program_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.affiliate_program_settings FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.affiliate_program_settings;
CREATE POLICY tenant_isolation ON public.affiliate_program_settings
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.affiliate_commissions IS
    'Affiliate commission ledger: ONE row per credited invoice (unique index), the earning on the '
    'money actually collected (paid − refunded), status pending -> approved -> paid, reversed when '
    'a refund claws it back, void when refused (a self-purchase earns nothing). Migration 354 '
    '(kanban t_7ed58583, Card 6E).';
COMMENT ON TABLE public.affiliate_payouts IS
    'A recorded payout to one affiliate: the total of the approved commissions it pays, the '
    'reference it was paid by, and when. CoreSwift records the payout; it does not move the money.';
