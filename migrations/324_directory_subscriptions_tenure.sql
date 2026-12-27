-- 324_directory_subscriptions_tenure.sql — recurring directory subscriptions with tenure
-- (kanban t_64f09d1f, David 2026-12-27: multi-tenant, visible on the contact record).
--
-- WHAT THE BOX HAD AFTER 323 (measured): a directory purchase landed in `purchases` one row per
-- purchase_id, tagged with its interval. Nothing recorded that two monthly rows belonged to the
-- SAME subscription, nothing could END a subscription (a cancelled plan stayed "active" until its
-- last period quietly elapsed and its rows kept accruing), and tenure was only a calendar-months
-- number since the first purchase — nobody could read "Premium · 6 months" or
-- "Premium · 6 months, ended <date>".
--
-- WHAT THIS ADDS (all additive; idempotent; safe to re-run):
--   1. `subscriptions` — ONE row per seller subscription (tenant, source_app, seller's
--      subscription id), carrying started_at, the current period, last cycle, status
--      active|cancelled, ended_at + end_reason (cancelled|downgraded|upgraded|replaced|ended).
--      Tenant table under the standard tenant_isolation policy (ENABLE + FORCE RLS).
--   2. `purchases.subscription_id` — the cycle row's link to its subscription.
--   3. `purchases.period_start`, `purchases.period_end` — the period that cycle paid for.
--   4. `purchases.status` CHECK widened to accept 'cancelled' (a subscription's paid cycles flip
--      to cancelled when it ends, so churn is readable; the money is still counted once in LTV).
--
-- No destructive statement in this file.

-- 1. Widen the status vocabulary so a cycle on a cancelled/downgraded subscription can flip.
ALTER TABLE public.purchases DROP CONSTRAINT IF EXISTS purchases_status_check;
ALTER TABLE public.purchases ADD CONSTRAINT purchases_status_check
    CHECK (status IN ('unpaid', 'paid', 'refunded', 'cancelled'));

-- 2. The subscription table.
CREATE TABLE IF NOT EXISTS public.subscriptions (
    id                    uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id             uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id            uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    product_id            uuid REFERENCES public.products(id) ON DELETE SET NULL,
    product_name          text NOT NULL,
    sku                   text,
    source_app            text NOT NULL,
    external_ref          text NOT NULL,
    interval              text NOT NULL DEFAULT 'monthly'
                          CHECK (interval IN ('monthly', 'quarterly', 'yearly')),
    amount_cents          bigint NOT NULL DEFAULT 0,
    currency              text NOT NULL DEFAULT 'USD',
    status                text NOT NULL DEFAULT 'active'
                          CHECK (status IN ('active', 'cancelled')),
    end_reason            text,
    started_at            timestamptz NOT NULL,
    last_cycle_at         timestamptz NOT NULL,
    current_period_start  timestamptz NOT NULL,
    current_period_end    timestamptz NOT NULL,
    ended_at              timestamptz,
    created_at            timestamptz NOT NULL DEFAULT now(),
    updated_at            timestamptz NOT NULL DEFAULT now()
);

-- One subscription per (workspace, seller app, seller subscription id), case-insensitive — the
-- webhook's upsert target and the idempotency key for renewed / cancelled retries.
CREATE UNIQUE INDEX IF NOT EXISTS subscriptions_tenant_app_ref_uniq
    ON public.subscriptions (tenant_id, lower(source_app), lower(external_ref));
CREATE INDEX IF NOT EXISTS subscriptions_tenant_contact_idx
    ON public.subscriptions (tenant_id, contact_id, started_at DESC);

ALTER TABLE public.subscriptions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.subscriptions FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.subscriptions;
CREATE POLICY tenant_isolation ON public.subscriptions
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.subscriptions IS
    'One row per recurring subscription a connected app sells to a contact (migration 324). Started_at / current period / status / ended_at live here so tenure (months on record, "Premium · 6 months") survives cancellation; each billed cycle is a purchases row linked by purchases.subscription_id. Tenant table under tenant_isolation.';

-- 3. The cycle row's link + the period it paid for.
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS subscription_id uuid;
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS period_start timestamptz;
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS period_end timestamptz;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'purchases_subscription_id_fkey'
           AND conrelid = 'public.purchases'::regclass
    ) THEN
        ALTER TABLE public.purchases
            ADD CONSTRAINT purchases_subscription_id_fkey
            FOREIGN KEY (subscription_id) REFERENCES public.subscriptions(id) ON DELETE SET NULL;
    END IF;
END $$;

CREATE INDEX IF NOT EXISTS purchases_subscription_idx
    ON public.purchases (tenant_id, subscription_id) WHERE subscription_id IS NOT NULL;
