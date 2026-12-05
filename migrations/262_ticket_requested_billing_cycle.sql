-- A PLAN REQUEST MUST RECORD THE INTERVAL THE CUSTOMER ASKED AT.
--
-- The upgrade modal offers two buttons per paid plan — "Request this plan" (monthly) and
-- "Request yearly — $290/yr" — and the yearly ask was carried only as PROSE inside the ticket
-- note. The operator queue showed `plans.price_monthly` ($29.00/mo) beside every row and its
-- "Seat this plan" press called PUT /api/admin/tenants/:id/plan with a bare `plan_slug`, so a
-- customer who asked at the annual price was indistinguishable from a monthly one and the seat
-- wrote the default cycle. That is a billing mismatch on a real sale: the request is a promise
-- about money, and a promise kept only in free text is not kept.
--
-- `tickets.requested_billing_cycle` is that fact as data, in the vocabulary `tenant_plans`
-- already stores ('monthly' | 'yearly'). NULL means "no interval was stated" (a signup ask or an
-- older row) and the operator treats it as monthly, exactly as before this column existed.
--
-- Additive and idempotent: a re-run (the fleet's runtime migration runners re-read the directory)
-- changes nothing, and no existing row is rewritten.
ALTER TABLE tickets ADD COLUMN IF NOT EXISTS requested_billing_cycle text;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'tickets_requested_billing_cycle_check'
           AND conrelid = 'tickets'::regclass
    ) THEN
        ALTER TABLE tickets
            ADD CONSTRAINT tickets_requested_billing_cycle_check
            CHECK (requested_billing_cycle IS NULL
                   OR requested_billing_cycle IN ('monthly', 'yearly'));
    END IF;
END
$$;
