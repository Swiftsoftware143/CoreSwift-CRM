-- 241 — A PLAN CARRIES ITS PAYMENT PROCESSOR, AND CHECKOUT DISPATCHES ON IT (kanban t_d1a19cf8)
--
-- Measured after t_4241f51d closed (head 596f134, migrations through 240):
--   * `plans.payment_provider` was EMPTY on all 7 plans and was FREE TEXT — nothing referenced it, no
--     writer validated it, and no checkout read it: `src/billing/checkout.rs` loaded the STRIPE slot
--     specifically and refused any other processor, so NMI and EPI could never be used by a plan;
--   * `plans.checkout_url` (a pasted hosted payment page) was the cosmetic path David ruled out: it
--     took no money in the product, heard no provider confirmation, and left a plan with TWO doors;
--   * nothing recorded whether a processor's Test connection had PASSED, so no screen could offer
--     "only the processors that actually work".
--
-- What this migration does:
--   1. `plans.payment_processor` — a REAL reference (`available_providers.key`), not free text. NULL
--      means "inherit the platform's active processor". Any legacy free-text value that named one of
--      the three real keys is carried across; the free-text column is then dropped, so a plan has ONE
--      processor fact.
--   2. The pasted hosted page (`plans.checkout_url`) is retired: any value is preserved in
--      `plans.legacy_payment_note` (an operator can still read what it was) and the column is dropped,
--      so no purchase path can use it any more.
--   3. `payment_processor_checks` — the persisted outcome of a Test connection, per workspace per
--      processor. The plan editor offers only processors whose latest test PASSED.
--   4. `plan_checkout_sessions` — one row per payment attempt, carrying the PROCESSOR's own id. The
--      webhook (never the return URL) flips it to paid and seats the plan; the unique index on
--      (provider, provider_session_id) is what makes a replayed delivery a no-op.
--   5. `booking_orders` gains the processor session that its deposit was created with, so a booking
--      deposit is confirmed by the same verified webhook.
--
-- Idempotent on purpose: applied by hand or on the next boot with the sqlx ledger, the state is the same.

-- 1 ── THE PLAN'S PROCESSOR, AS A REAL REFERENCE ───────────────────────────────────────────────────
ALTER TABLE plans
    ADD COLUMN IF NOT EXISTS payment_processor varchar(16);

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'plans_payment_processor_fkey'
    ) THEN
        ALTER TABLE plans
            ADD CONSTRAINT plans_payment_processor_fkey
            FOREIGN KEY (payment_processor) REFERENCES available_providers(key) ON DELETE RESTRICT;
    END IF;
END $$;

-- Carry any legacy free-text value that names a real processor. Anything else (a vendor name, a typo)
-- is NOT guessed at: it becomes a note so the operator can see what was there.
ALTER TABLE plans ADD COLUMN IF NOT EXISTS legacy_payment_note text;

UPDATE plans
   SET payment_processor = lower(btrim(payment_provider))
 WHERE payment_processor IS NULL
   AND lower(btrim(coalesce(payment_provider, ''))) IN ('stripe', 'nmi', 'epi');

UPDATE plans
   SET legacy_payment_note = 'Retired payment-provider value: ' || btrim(payment_provider)
 WHERE coalesce(btrim(payment_provider), '') <> ''
   AND lower(btrim(payment_provider)) NOT IN ('stripe', 'nmi', 'epi');

-- 2 ── THE COSMETIC HOSTED PAGE IS RETIRED (one live route to payment) ─────────────────────────────
UPDATE plans
   SET legacy_payment_note = COALESCE(legacy_payment_note || ' · ', '')
                             || 'Retired hosted payment page: ' || btrim(checkout_url)
 WHERE coalesce(btrim(checkout_url), '') <> '';

ALTER TABLE plans DROP COLUMN IF EXISTS checkout_url;
ALTER TABLE plans DROP COLUMN IF EXISTS payment_provider;

-- 3 ── THE PERSISTED TEST-CONNECTION VERDICT ──────────────────────────────────────────────────────
CREATE TABLE IF NOT EXISTS payment_processor_checks (
    tenant_id  uuid         NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    provider   varchar(16)  NOT NULL REFERENCES available_providers(key) ON DELETE RESTRICT,
    ok         boolean      NOT NULL,
    message    text         NOT NULL DEFAULT '',
    checked_at timestamptz  NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, provider)
);

-- 4 ── ONE ROW PER PAYMENT ATTEMPT, KEYED BY THE PROCESSOR'S OWN ID ───────────────────────────────
CREATE TABLE IF NOT EXISTS plan_checkout_sessions (
    id                     uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id              uuid        NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    plan_id                uuid        NOT NULL REFERENCES plans(id) ON DELETE RESTRICT,
    provider               varchar(16) NOT NULL REFERENCES available_providers(key) ON DELETE RESTRICT,
    -- The processor's own handle (Stripe cs_…, NMI token-id, EPI session id). The webhook matches it;
    -- the buyer's browser is never trusted for it.
    provider_session_id    text        NOT NULL,
    provider_transaction_id text,
    amount_cents           bigint      NOT NULL CHECK (amount_cents > 0),
    currency               text        NOT NULL DEFAULT 'usd',
    billing_interval       text        NOT NULL DEFAULT 'month',
    status                 text        NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'paid', 'failed', 'expired')),
    checkout_url           text,
    metadata               jsonb       NOT NULL DEFAULT '{}'::jsonb,
    created_at             timestamptz NOT NULL DEFAULT now(),
    paid_at                timestamptz
);

CREATE UNIQUE INDEX IF NOT EXISTS plan_checkout_sessions_provider_uniq
    ON plan_checkout_sessions (provider, provider_session_id);
CREATE INDEX IF NOT EXISTS plan_checkout_sessions_pending
    ON plan_checkout_sessions (tenant_id, provider, created_at DESC)
    WHERE status = 'pending';

-- 5 ── A BOOKING DEPOSIT IS CONFIRMED BY THE SAME VERIFIED WEBHOOK ────────────────────────────────
ALTER TABLE booking_orders ADD COLUMN IF NOT EXISTS processor_session_id text;
ALTER TABLE booking_orders ADD COLUMN IF NOT EXISTS processor_checkout_url text;

CREATE INDEX IF NOT EXISTS booking_orders_processor_idx
    ON booking_orders (tenant_id, processor_session_id)
    WHERE processor_session_id IS NOT NULL;

-- The outcome a verified delivery produced, kept beside the evidence row: 'plan_activated',
-- 'booking_paid', or 'no_match'. NULL = an event that changes no money (recorded evidence only).
ALTER TABLE payment_webhook_events ADD COLUMN IF NOT EXISTS fulfilment text;
