-- Abandoned checkout capture (kanban t_6e961bcf).
--
-- A buyer who starts a checkout and never pays already leaves a row behind:
--   * a payment-link checkout (POST /api/public/pay-links/:code/start) creates the contact, the
--     invoice (status 'sent') and a pending `invoice_payments` row BEFORE payment;
--   * a plan checkout (POST /api/billing/checkout/session) writes a `plan_checkout_sessions` row
--     with status 'pending'.
-- Nothing turned those rows into a follow-up. A 5-minute sweep now does: for a checkout still
-- unpaid after 30 minutes it writes ONE `cart.abandoned` event through the one sequence event
-- writer, which enrols only the sequences the workspace itself switched on for that trigger.
--
-- `cart_abandoned_at` is the claim marker: NULL = not looked at yet, a timestamp = the sweep has
-- already dealt with this checkout. It is stamped ATOMICALLY (the UPDATE carries the "still
-- unpaid" predicate), so a checkout that pays before the sweep fires never fires, and one
-- checkout can never write two events (the event's own idempotency key is UNIQUE as well).
--
-- Idempotent by construction (ADD COLUMN IF NOT EXISTS / CREATE INDEX IF NOT EXISTS) so a boot
-- retry or a hand run cannot fail on a second pass.
ALTER TABLE invoice_payments
    ADD COLUMN IF NOT EXISTS cart_abandoned_at timestamptz;

ALTER TABLE plan_checkout_sessions
    ADD COLUMN IF NOT EXISTS cart_abandoned_at timestamptz;

COMMENT ON COLUMN invoice_payments.cart_abandoned_at IS
    'Set when the abandoned-checkout sweep fired cart.abandoned for this pending payment. NULL = not fired. Never set for a payment that settled first.';

COMMENT ON COLUMN plan_checkout_sessions.cart_abandoned_at IS
    'Set when the abandoned-checkout sweep fired cart.abandoned for this pending plan checkout session. NULL = not fired.';

-- The sweep reads only rows that are still pending and unclaimed; keep that lookup small on a
-- table that grows with every checkout attempt. LEADING COLUMN IS tenant_id (architecture rule 5:
-- every non-primary index on a tenant table leads with it) — the same order the tables' own
-- tenant-scoped reads want.
CREATE INDEX IF NOT EXISTS invoice_payments_cart_abandon_scan
    ON invoice_payments (tenant_id, created_at)
    WHERE status = 'pending' AND cart_abandoned_at IS NULL;

CREATE INDEX IF NOT EXISTS plan_checkout_sessions_cart_abandon_scan
    ON plan_checkout_sessions (tenant_id, created_at)
    WHERE status = 'pending' AND cart_abandoned_at IS NULL;
