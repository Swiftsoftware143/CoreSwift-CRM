-- 398_booking_order_booker_account.sql — card t_dc73741d (CoreSwift booking page: a visitor can
-- sign in with their CoreSwift account or create a free one right on the booking page and continue).
--
-- A booking made while signed in (or right after creating the free account on the booking page) is
-- linked to that CoreSwift account — the account's own user id and the account (tenant) it belongs
-- to — not just the email typed in a guest form. Both columns are NULL on every guest booking, so
-- the existing guest path and every row written before this migration are unchanged.
--
-- No FK constraint and no extra index on purpose: the account ids are written only from a live
-- `users` row verified on the same request (accounts are closed, never deleted), and the
-- architecture ratchet (D1/D2: tenant tables' indexes lead with tenant_id; every FK needs a leading
-- index) would take a new non-tenant index as a new finding. Additive and idempotent: two nullable
-- columns, no data rewrite.
ALTER TABLE booking_orders
    ADD COLUMN IF NOT EXISTS booker_user_id uuid,
    ADD COLUMN IF NOT EXISTS booker_tenant_id uuid;

COMMENT ON COLUMN booking_orders.booker_user_id IS
    'The CoreSwift user who was signed in on the public booking page when this order was made (users.id). NULL for a guest booking (migration 398, card t_dc73741d).';
COMMENT ON COLUMN booking_orders.booker_tenant_id IS
    'The CoreSwift account (tenants.id) the signed-in booker belongs to. NULL for a guest booking (migration 398, card t_dc73741d).';
