-- CARD 19 (kanban t_1064fdee) — SPOT NUMBERS ON A PLACEMENT.
--
-- "One live entry per date, slot and spot number. If a slot has four spots, number them 1 to 4.
-- Enforce it with a unique rule in Postgres covering holds and paid bookings. The second person is
-- refused by the database, even if both click at the same instant."
--
-- The server already refuses the fifth buyer (proved: 50 at once on a 4-spot slot, 4 winners, 20
-- rounds). This adds the database's own refusal for the rows money has been taken on: two CONFIRMED
-- bookings can never hold the same spot number of the same slot. Hold rows are deliberately left out
-- of the index because a hold's claim ends with its timer, and a partial index cannot read now().
--
-- Additive and reversible: drop the index, drop the column.
ALTER TABLE booking_bookings ADD COLUMN IF NOT EXISTS spot_no integer;

CREATE UNIQUE INDEX IF NOT EXISTS uq_booking_bookings_spot_confirmed
    ON booking_bookings (slot_id, spot_no)
    WHERE spot_no IS NOT NULL AND status = 'confirmed';
