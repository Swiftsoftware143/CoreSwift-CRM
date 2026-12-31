-- 359_subscriptions_billing.sql — SUBSCRIPTIONS AND RENEWAL REMINDERS (kanban t_80381fca, Card 15)
--
-- WHAT THE BOX HAD AFTER 358 (measured): a `subscriptions` table written ONLY by sibling-app purchase
-- sync (tenant, contact, product, interval, amount, status active|cancelled, current period). Nothing
-- created a subscription from a CoreSwift sale, nothing scheduled a reminder, nothing ever charged a
-- saved card on a renewal date, and there was no legal record of the terms accepted or the notices
-- sent.
--
-- WHAT THIS ADDS (all additive; idempotent; safe to re-run):
--   1. `subscriptions` — the card's own record: trial end, card (last four, expiry, brand), the
--      processor handle that charges it, the status vocabulary the card names (trialing, active,
--      past_due, paused, canceling, canceled — the legacy 'cancelled' stays valid for sibling sync),
--      the pending price increase, the cancel/pause state, an unguessable portal token for the
--      customer page, and the accepted terms version.
--   2. `subscription_notices` — EVERY notice scheduled, sent, skipped or cancelled: the legal record.
--      One row per (subscription, dedupe key) so a reminder is scheduled once per period/anchor.
--   3. `subscription_charges` — the charge job's ledger: one row per renewal-period attempt, a
--      unique idempotency key per period so running the job twice charges ONCE, and a partial
--      unique index so a period can never be charged twice successfully.
--   4. `subscription_settings` — per workspace: whether auto-renewal billing is live for customers
--      (off until the renewal terms are lawyer-approved; a portfolio/owner workspace may test).
--   5. `renewal_location_rules` — per location (country/state): whether an advance monthly renewal
--      reminder is mandatory, and the minimum notice. Rows count ONLY after a lawyer approved them;
--      the table starts EMPTY.
--   6. `subscription_terms_acceptances` — proof of the terms each customer accepted.
--   7. `subscription_payment_requests` — an invoice raised to update a card / pay a failed renewal,
--      linked back to its subscription so the paid invoice charges the period and swaps the card.
--   8. `subscription_retention` — the keeping-them items, per workspace, OFF (draft) until switched on.
--   9. `products` — the item's reminder approval (snapshot of every message + timing the owner
--      approved before the subscription item goes on sale).
--  10. `invoice_payments` — the card's last four / expiry / brand when the processor answered them.
--
-- No destructive statement in this file.

-- 1. Status and interval vocabulary on subscriptions.
ALTER TABLE public.subscriptions DROP CONSTRAINT IF EXISTS subscriptions_status_check;
ALTER TABLE public.subscriptions ADD CONSTRAINT subscriptions_status_check
    CHECK (status IN ('active', 'trialing', 'past_due', 'paused', 'canceling', 'canceled', 'cancelled'));

ALTER TABLE public.subscriptions DROP CONSTRAINT IF EXISTS subscriptions_interval_check;
ALTER TABLE public.subscriptions ADD CONSTRAINT subscriptions_interval_check
    CHECK (interval IN ('weekly', 'monthly', 'quarterly', 'yearly'));

ALTER TABLE public.subscriptions
    ADD COLUMN IF NOT EXISTS trial_end timestamptz,
    ADD COLUMN IF NOT EXISTS card_last4 text,
    ADD COLUMN IF NOT EXISTS card_brand text,
    ADD COLUMN IF NOT EXISTS card_exp_month smallint,
    ADD COLUMN IF NOT EXISTS card_exp_year smallint,
    ADD COLUMN IF NOT EXISTS payment_provider text,
    ADD COLUMN IF NOT EXISTS vault_id text,
    ADD COLUMN IF NOT EXISTS auto_renew boolean NOT NULL DEFAULT true,
    ADD COLUMN IF NOT EXISTS reminders_enabled boolean NOT NULL DEFAULT true,
    ADD COLUMN IF NOT EXISTS monthly_reminder_requested boolean NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS next_amount_cents bigint,
    ADD COLUMN IF NOT EXISTS price_change_at timestamptz,
    ADD COLUMN IF NOT EXISTS cancel_at_period_end boolean NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS cancel_reason text,
    ADD COLUMN IF NOT EXISTS cancel_requested_at timestamptz,
    ADD COLUMN IF NOT EXISTS paused_at timestamptz,
    ADD COLUMN IF NOT EXISTS pause_reason text,
    ADD COLUMN IF NOT EXISTS past_due_since timestamptz,
    ADD COLUMN IF NOT EXISTS portal_token uuid NOT NULL DEFAULT gen_random_uuid(),
    ADD COLUMN IF NOT EXISTS terms_version text,
    ADD COLUMN IF NOT EXISTS terms_accepted_at timestamptz;

CREATE UNIQUE INDEX IF NOT EXISTS subscriptions_portal_token_uniq
    ON public.subscriptions (portal_token);
CREATE INDEX IF NOT EXISTS subscriptions_tenant_period_end_idx
    ON public.subscriptions (tenant_id, current_period_end)
    WHERE status IN ('active', 'trialing', 'past_due', 'canceling');

COMMENT ON COLUMN public.subscriptions.portal_token IS
    'The unguessable token of the customer''s own subscription page (/s/<token>): see the plan, update the card, change plan, pause or cancel.';

-- 2. Every notice: the legal record (what was scheduled, what was sent, its exact text).
CREATE TABLE IF NOT EXISTS public.subscription_notices (
    id                   uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id            uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    subscription_id      uuid NOT NULL REFERENCES public.subscriptions(id) ON DELETE CASCADE,
    kind                 text NOT NULL CHECK (kind IN (
                            'renewal_30d', 'renewal_7d', 'renewal_3d', 'trial_ending_3d',
                            'price_increase_30d', 'card_expiring_30d', 'card_expiring_7d',
                            'payment_received', 'payment_failed', 'payment_recovered',
                            'subscription_started', 'subscription_renewed', 'subscription_canceled',
                            'winback_draft')),
    dedupe_key           text NOT NULL,
    scheduled_for        timestamptz NOT NULL,
    status               text NOT NULL DEFAULT 'scheduled'
                         CHECK (status IN ('scheduled', 'sent', 'skipped', 'cancelled', 'failed', 'draft')),
    anchor               text,
    to_email             text,
    subject              text,
    body                 text,
    sent_at              timestamptz,
    outbound_message_id  uuid,
    reason               text,
    meta                 jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at           timestamptz NOT NULL DEFAULT now(),
    updated_at           timestamptz NOT NULL DEFAULT now(),
    UNIQUE (subscription_id, dedupe_key)
);

CREATE INDEX IF NOT EXISTS subscription_notices_due_idx
    ON public.subscription_notices (scheduled_for)
    WHERE status = 'scheduled';
CREATE INDEX IF NOT EXISTS subscription_notices_sub_idx
    ON public.subscription_notices (tenant_id, subscription_id, scheduled_for);

ALTER TABLE public.subscription_notices ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.subscription_notices FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.subscription_notices;
CREATE POLICY tenant_isolation ON public.subscription_notices
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.subscription_notices IS
    'The legal record of every subscription notice: scheduled renewal/trial/price/card reminders, payment received/failed, cancellation and win-back drafts. body/subject/to_email hold exactly what was sent, when. Tenant table under tenant_isolation.';

-- 3. The charge ledger: one row per renewal-period attempt; unique key per period.
CREATE TABLE IF NOT EXISTS public.subscription_charges (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id          uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    subscription_id    uuid NOT NULL REFERENCES public.subscriptions(id) ON DELETE CASCADE,
    period_start       timestamptz NOT NULL,
    period_end         timestamptz NOT NULL,
    amount_cents       bigint NOT NULL CHECK (amount_cents > 0),
    currency           text NOT NULL DEFAULT 'USD',
    attempt            smallint NOT NULL DEFAULT 1,
    status             text NOT NULL DEFAULT 'pending'
                       CHECK (status IN ('pending', 'succeeded', 'failed', 'skipped')),
    scheduled_for      timestamptz NOT NULL DEFAULT now(),
    attempted_at       timestamptz,
    provider           text,
    provider_txn_id    text,
    failure_reason     text,
    retryable          boolean,
    recovered          boolean NOT NULL DEFAULT false,
    idempotency_key    text NOT NULL UNIQUE,
    purchase_id        uuid,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now()
);

-- ONE successful charge per renewal period, whatever the job's timing.
CREATE UNIQUE INDEX IF NOT EXISTS subscription_charges_one_success_per_period
    ON public.subscription_charges (subscription_id, period_end)
    WHERE status = 'succeeded';
CREATE INDEX IF NOT EXISTS subscription_charges_due_idx
    ON public.subscription_charges (scheduled_for)
    WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS subscription_charges_sub_idx
    ON public.subscription_charges (tenant_id, subscription_id, period_end, attempt);

ALTER TABLE public.subscription_charges ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.subscription_charges FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.subscription_charges;
CREATE POLICY tenant_isolation ON public.subscription_charges
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.subscription_charges IS
    'The renewal charge job ledger. idempotency_key is per renewal period (attempt 1) so a double run charges once; retries add attempts keyed per period+attempt; a partial unique index allows at most one succeeded charge per (subscription, period_end).';

-- 4. Per-workspace auto-renewal billing switch (off until the renewal terms are lawyer-approved).
CREATE TABLE IF NOT EXISTS public.subscription_settings (
    tenant_id            uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    lawyer_approved_at   timestamptz,
    lawyer_approved_by   text,
    lawyer_approval_note text,
    auto_renew_live      boolean NOT NULL DEFAULT false,
    updated_at           timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE public.subscription_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.subscription_settings FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.subscription_settings;
CREATE POLICY tenant_isolation ON public.subscription_settings
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

-- 5. Location rules — EMPTY until a lawyer approves rows. Only lawyer_approved rows are read.
CREATE TABLE IF NOT EXISTS public.renewal_location_rules (
    id                        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    country_code              text NOT NULL,
    region_code               text NOT NULL DEFAULT '',
    monthly_reminder_required boolean NOT NULL DEFAULT false,
    min_notice_days           integer NOT NULL DEFAULT 0 CHECK (min_notice_days >= 0),
    lawyer_approved           boolean NOT NULL DEFAULT false,
    lawyer_approved_by        text,
    lawyer_approved_at        timestamptz,
    notes                     text,
    created_at                timestamptz NOT NULL DEFAULT now(),
    UNIQUE (country_code, region_code)
);
COMMENT ON TABLE public.renewal_location_rules IS
    'Advance-notice rules by customer location. The table starts EMPTY and rows are honoured ONLY when lawyer_approved = true AND lawyer_approved_at IS NOT NULL — load location rules only after a lawyer has checked them.';
-- Reference table (no tenant column): the app reads it directly, like the plans table.

-- 6. Terms each customer accepted (the legal record).
CREATE TABLE IF NOT EXISTS public.subscription_terms_acceptances (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    subscription_id uuid NOT NULL REFERENCES public.subscriptions(id) ON DELETE CASCADE,
    terms_version text NOT NULL,
    terms_text    text NOT NULL,
    terms_hash    text NOT NULL,
    accepted_at   timestamptz NOT NULL DEFAULT now(),
    accepted_via  text NOT NULL DEFAULT 'checkout',
    accepted_ip   text,
    user_agent    text,
    UNIQUE (subscription_id, terms_version)
);
ALTER TABLE public.subscription_terms_acceptances ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.subscription_terms_acceptances FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.subscription_terms_acceptances;
CREATE POLICY tenant_isolation ON public.subscription_terms_acceptances
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

-- 7. Invoices raised by the customer's own page (update card / pay a failed renewal).
CREATE TABLE IF NOT EXISTS public.subscription_payment_requests (
    invoice_id      uuid PRIMARY KEY REFERENCES public.invoices(id) ON DELETE CASCADE,
    tenant_id       uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    subscription_id uuid NOT NULL REFERENCES public.subscriptions(id) ON DELETE CASCADE,
    kind            text NOT NULL DEFAULT 'update_card' CHECK (kind IN ('update_card', 'plan_change')),
    period_start    timestamptz,
    period_end      timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now(),
    resolved_at     timestamptz
);
CREATE INDEX IF NOT EXISTS subscription_payment_requests_sub_idx
    ON public.subscription_payment_requests (tenant_id, subscription_id, created_at DESC);
ALTER TABLE public.subscription_payment_requests ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.subscription_payment_requests FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.subscription_payment_requests;
CREATE POLICY tenant_isolation ON public.subscription_payment_requests
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

-- 8. Retention items — drafted, OFF until the owner switches them on.
CREATE TABLE IF NOT EXISTS public.subscription_retention (
    tenant_id  uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    kind       text NOT NULL CHECK (kind IN ('first_30_days', 'monthly_results', 'risk_alert',
                                             'gift_6_month', 'gift_12_month')),
    enabled    boolean NOT NULL DEFAULT false,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, kind)
);
ALTER TABLE public.subscription_retention ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.subscription_retention FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.subscription_retention;
CREATE POLICY tenant_isolation ON public.subscription_retention
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

INSERT INTO public.subscription_retention (tenant_id, kind, enabled)
SELECT t.id, k.kind, false
  FROM public.tenants t
 CROSS JOIN (VALUES ('first_30_days'), ('monthly_results'), ('risk_alert'),
                    ('gift_6_month'), ('gift_12_month')) AS k(kind)
ON CONFLICT (tenant_id, kind) DO NOTHING;

-- 9. The item's approved reminder copy + timing.
ALTER TABLE public.products
    ADD COLUMN IF NOT EXISTS subscription_reminders_approved_at timestamptz,
    ADD COLUMN IF NOT EXISTS subscription_reminders_approved_by text,
    ADD COLUMN IF NOT EXISTS subscription_reminders_snapshot jsonb;

-- 10. The card details the processor answered, kept on the payment row.
ALTER TABLE public.invoice_payments
    ADD COLUMN IF NOT EXISTS card_last4 text,
    ADD COLUMN IF NOT EXISTS card_brand text,
    ADD COLUMN IF NOT EXISTS card_exp_month smallint,
    ADD COLUMN IF NOT EXISTS card_exp_year smallint;
