-- Seat Stripe in the provider catalogue so the operator can paste the platform's card-checkout key.
--
-- Why (kanban t_da0e10b9: "every paid plan's payment page answers 404 — buyers cannot actually pay"):
-- the surface that turns a buyer's click into a charge now exists — `POST /api/billing/checkout/session`
-- mints a real Stripe Checkout Session from the plan row — but a key has to be STORED somewhere, and the
-- only place the console can store one is the provider catalogue (`provider_keys` upsert validates the
-- provider against this table). Without a row here the checkout route answers "no payment provider key"
-- forever, whatever the operator has in his hands.
--
-- idempotent: the boot runner re-reads every file on each start.
INSERT INTO available_providers (key, name, description, requires_base_url, requires_metadata, icon, coming_soon)
SELECT 'stripe',
       'Stripe',
       'Card payments — buyers press Pay by card on a plan and Stripe''s own hosted page takes the money. The secret key is stored sealed; a Stripe-compatible endpoint can be set as the base URL.',
       true, '[]'::jsonb, 'credit-card', false
WHERE NOT EXISTS (SELECT 1 FROM available_providers WHERE key = 'stripe');

-- Prove the seat landed (the runner records a NOTICE; an absent row is the failure).
DO $$
DECLARE n int;
BEGIN
    SELECT count(*) INTO n FROM available_providers WHERE key = 'stripe';
    IF n <> 1 THEN
        RAISE EXCEPTION '227: stripe not seated in available_providers, found %', n;
    END IF;
    RAISE NOTICE '227: stripe seated in available_providers';
END $$;
