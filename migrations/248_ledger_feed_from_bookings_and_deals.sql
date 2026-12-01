-- 247 — feed PAID BOOKINGS and WON DEALS into the purchases ledger (kanban C8)
--
-- David, 2026-12-01: "everything has to be able to be done by the user in the account" and one number
-- should answer for what a customer is worth. Until this, lifetime value only knew about purchases typed
-- in by hand; the money the account had already recorded — a paid booking order, a won deal — sat in two
-- other tables and never reached the ledger.
--
-- Two rules this migration keeps:
--   * IDEMPOTENT: the unique index on (tenant_id, source, external_ref) is the claim. Running the backfill
--     twice cannot double-count a sale, which is why it is safe to re-run.
--   * HONEST ABOUT WHAT IT CANNOT DO: a purchase row requires a contact. An order or deal with no contact
--     cannot be attributed to anybody, so it is NOT invented here — the card's own acceptance says such a
--     row must stay out of a lifetime value rather than be filed against a guess.

-- Paid booking orders that name a contact.
INSERT INTO purchases
    (tenant_id, contact_id, product_name, amount_cents, currency, status, interval, source,
     external_ref, paid_at, note)
SELECT o.tenant_id,
       o.contact_id,
       COALESCE('Booking: ' || c.name, 'Booking'),
       COALESCE(o.total_cents, 0),
       COALESCE(c.currency, 'USD'),
       'paid',
       'one_off',
       'booking',
       o.id::text,
       COALESCE(o.paid_at, o.created_at),
       'backfilled from booking_orders (paid)'
  FROM booking_orders o
  LEFT JOIN booking_calendars c ON c.id = o.calendar_id
 WHERE o.contact_id IS NOT NULL
   AND o.payment_status = 'paid'
   AND COALESCE(o.total_cents, 0) > 0
ON CONFLICT (tenant_id, source, external_ref) WHERE external_ref IS NOT NULL DO NOTHING;

-- Won opportunities that name a contact and carry a value.
INSERT INTO purchases
    (tenant_id, contact_id, product_name, amount_cents, currency, status, interval, source,
     external_ref, paid_at, note)
SELECT p.tenant_id,
       p.contact_id,
       COALESCE(NULLIF(btrim(p.name), ''), 'Won deal'),
       ROUND(COALESCE(p.value, 0) * 100)::bigint,
       COALESCE(p.currency, 'USD'),
       'paid',
       'one_off',
       'deal',
       p.id::text,
       COALESCE(p.updated_at, p.created_at),
       'backfilled from opportunities (won)'
  FROM opportunities p
 WHERE p.contact_id IS NOT NULL
   AND p.is_won = true
   AND COALESCE(p.value, 0) > 0
ON CONFLICT (tenant_id, source, external_ref) WHERE external_ref IS NOT NULL DO NOTHING;
