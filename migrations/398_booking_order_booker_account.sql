-- 398_booking_order_booker_account.sql — card t_dc73741d (CoreSwift booking page: a visitor can
-- sign in with their CoreSwift account or create a free one right on the booking page and continue).
--
-- A booking made while signed in (or right after creating the free account on the booking page) is
-- linked to that CoreSwift account — the account's own user id and the account (tenant) it belongs
-- to — not just the email typed in a guest form. Both columns are NULL on every guest booking, so
-- the existing guest path and every row written before this migration are unchanged.
--
-- ON DELETE SET NULL: closing or deleting a CoreSwift account never deletes a business's booking.
-- Additive and idempotent: two nullable columns + one partial index, no data rewrite.
ALTER TABLE booking_orders
    ADD COLUMN IF NOT EXISTS booker_user_id uuid REFERENCES users(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS booker_tenant_id uuid REFERENCES tenants(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_booking_orders_booker_user
    ON booking_orders (booker_user_id)
    WHERE booker_user_id IS NOT NULL;

COMMENT ON COLUMN booking_orders.booker_user_id IS
    'The CoreSwift user who was signed in on the public booking page when this order was made (users.id). NULL for a guest booking (migration 398, card t_dc73741d).';
COMMENT ON COLUMN booking_orders.booker_tenant_id IS
    'The CoreSwift account (tenants.id) the signed-in booker belongs to. NULL for a guest booking (migration 398, card t_dc73741d).';
