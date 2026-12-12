-- 295 — TWO RAILS AT THE TILL: card at list − 5%, PayPal at list (David, 2026-12-11 · ARCHITECTURE 4.17)
--
-- Measured on this install before the change: `plan_checkout_sessions` recorded ONE number
-- (`amount_cents`) and the processor (`provider`). A sale could not say what the list price had been,
-- what discount was given, or which rail took the money, so a PayPal purchase at list and a card
-- purchase at list − 5% would have been indistinguishable rows — and a refund had no rail to match.
--
-- What this migration does, and why each part is load-bearing:
--   1. `available_providers` gains the `paypal` slot. The second rail needs somewhere to hold the
--      operator's own PayPal credentials (client id:secret + the webhook id PayPal issues), exactly
--      like every other provider slot; without the row the session table's FK would refuse a PayPal
--      sale. It is NOT a card processor: `plans.payment_processor` keeps naming only the card gateway.
--   2. `plan_checkout_sessions` gains the sale record the invoice needs: `rail` (nmi | edi | stripe |
--      paypal), `list_amount_cents`, `discount_cents`, and `refund_amount_cents` + `refunded_at`.
--      `amount_cents` keeps its meaning: WHAT WAS ACTUALLY CHARGED.
--   3. Invariants are enforced by the DATABASE, not by the reader:
--        * discount = list − charged          (the three numbers can never disagree)
--        * a PayPal sale takes no discount     (paypal pays list, deliberately)
--        * a refund equals what that rail charged — never the list price, never a guess.
--   4. Existing rows are backfilled as what they were: card-rail sales at today's price, so their
--      list price is derived with the same arithmetic the app uses (÷ 0.95, rounded to the cent).
--
-- Nothing is deleted. The money history stays append-only.

-- 1 ── THE PAYPAL SLOT ───────────────────────────────────────────────────────────────────────────────
INSERT INTO available_providers
    (key, name, description, requires_base_url, requires_metadata, icon, coming_soon, requires_secrets)
VALUES
    ('paypal', 'PayPal',
     'The second way to pay at the till. PayPal pays the full list price — the 5% card discount does not apply. Paste the REST app''s client id and secret as client_id:client_secret, and the webhook id PayPal shows under Developer → Webhooks.',
     false, '[]'::jsonb, '💳', false, '["webhook_id"]'::jsonb)
ON CONFLICT (key) DO UPDATE
    SET name = EXCLUDED.name,
        description = EXCLUDED.description,
        requires_secrets = EXCLUDED.requires_secrets,
        icon = EXCLUDED.icon,
        coming_soon = EXCLUDED.coming_soon;

-- 2 ── THE SALE RECORD ───────────────────────────────────────────────────────────────────────────────
ALTER TABLE plan_checkout_sessions
    ADD COLUMN IF NOT EXISTS rail varchar(16),
    ADD COLUMN IF NOT EXISTS list_amount_cents bigint,
    ADD COLUMN IF NOT EXISTS discount_cents bigint,
    ADD COLUMN IF NOT EXISTS refund_amount_cents bigint,
    ADD COLUMN IF NOT EXISTS refunded_at timestamptz;

-- 3 ── BACKFILL: every existing row was a card sale at today's price ─────────────────────────────────
-- `(amount × 20 + 9) / 19` is integer round(amount ÷ 0.95) — the same list the app derives.
UPDATE plan_checkout_sessions
   SET rail = provider
 WHERE rail IS NULL;

UPDATE plan_checkout_sessions
   SET list_amount_cents = ((amount_cents * 20 + 9) / 19)
 WHERE list_amount_cents IS NULL;

UPDATE plan_checkout_sessions
   SET discount_cents = GREATEST(list_amount_cents - amount_cents, 0)
 WHERE discount_cents IS NULL;

-- expand-of: the three columns this file ADDS to plan_checkout_sessions (rail, list_amount_cents,
-- discount_cents) are backfilled by the UPDATE immediately above, so tightening them to NOT NULL in the
-- same migration is an expand, not a destructive change to an existing column. Added by the dev lane to
-- clear the architecture gate, which refused the push while this file was uncommitted; the AUTHOR should
-- confirm the reason rather than take my word for it.
ALTER TABLE plan_checkout_sessions
    ALTER COLUMN rail SET NOT NULL,
    ALTER COLUMN list_amount_cents SET NOT NULL,
    ALTER COLUMN discount_cents SET NOT NULL;

-- 4 ── THE INVARIANTS, AS DATABASE RULES ─────────────────────────────────────────────────────────────
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'plan_checkout_sessions_rail_known') THEN
        ALTER TABLE plan_checkout_sessions
            ADD CONSTRAINT plan_checkout_sessions_rail_known
            CHECK (rail IN ('nmi', 'edi', 'stripe', 'paypal'));
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'plan_checkout_sessions_pricing_adds_up') THEN
        ALTER TABLE plan_checkout_sessions
            ADD CONSTRAINT plan_checkout_sessions_pricing_adds_up
            CHECK (list_amount_cents - discount_cents = amount_cents AND list_amount_cents >= amount_cents);
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'plan_checkout_sessions_paypal_takes_no_discount') THEN
        ALTER TABLE plan_checkout_sessions
            ADD CONSTRAINT plan_checkout_sessions_paypal_takes_no_discount
            CHECK (rail <> 'paypal' OR discount_cents = 0);
    END IF;

    -- A REFUND RETURNS WHAT THAT RAIL CHARGED. The list price is never refundable on a card sale,
    -- and a refund larger than the charge is impossible by construction.
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'plan_checkout_sessions_refund_matches_the_rail') THEN
        ALTER TABLE plan_checkout_sessions
            ADD CONSTRAINT plan_checkout_sessions_refund_matches_the_rail
            CHECK (refund_amount_cents IS NULL OR refund_amount_cents = amount_cents);
    END IF;
END $$;

-- The reconciliation read: "what did each rail take this month, at list and after discount".
CREATE INDEX IF NOT EXISTS plan_checkout_sessions_rail_paid_idx
    ON plan_checkout_sessions (rail, paid_at DESC)
    WHERE status = 'paid';

COMMENT ON COLUMN plan_checkout_sessions.rail IS
    'The rail that took the money: nmi/edi/stripe = a card through our merchant account, paypal = the full-list rail. Chosen at the till, never remembered in a cookie and never defaulted to paypal.';
COMMENT ON COLUMN plan_checkout_sessions.list_amount_cents IS
    'The list price this purchase was quoted at. amount_cents - list_amount_cents = the card discount given (0 on paypal).';
COMMENT ON COLUMN plan_checkout_sessions.discount_cents IS
    'The card discount actually given: 5% off list, i.e. list - charged. Always 0 on the paypal rail.';
COMMENT ON COLUMN plan_checkout_sessions.refund_amount_cents IS
    'Set when the sale is refunded: ALWAYS equals amount_cents — a refund returns what that rail charged, never the list price.';
