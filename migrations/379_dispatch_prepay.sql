-- 379_dispatch_prepay.sql
-- PREPAY FOR DISPATCH (David 2026-12-31).
--
-- A booking the customer has ALREADY PAID FOR is a different job on the ground: the subcontractor
-- does not collect at the door, and the owner is not chasing a payment afterwards. The money is
-- taken by whoever sold the booking (the directory's own checkout); dispatch only RECORDS that it
-- happened and shows it to the person doing the work — it never charges anybody.
--
-- prepaid            the customer has paid in full for this work
-- prepaid_cents      what they paid, in cents (never inferred: 0 would mean "free", so a prepaid
--                    job must carry a positive amount — see the CHECK)
-- prepaid_reference  the seller's own reference (payment id, receipt number) for reconciliation
-- prepaid_at         when it was paid
--
-- A job that is NOT prepaid is untouched by all of this: the columns default to false/NULL and the
-- board, the portal and the payout path behave exactly as they did before.

ALTER TABLE dispatch_jobs
    ADD COLUMN IF NOT EXISTS prepaid           boolean NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS prepaid_cents     bigint,
    ADD COLUMN IF NOT EXISTS prepaid_reference text,
    ADD COLUMN IF NOT EXISTS prepaid_at        timestamptz;

-- A prepaid job without a positive amount is a contradiction, and the database is where that gets
-- decided rather than four different callers.
ALTER TABLE dispatch_jobs
    DROP CONSTRAINT IF EXISTS dispatch_jobs_prepaid_amount_check;
ALTER TABLE dispatch_jobs
    ADD CONSTRAINT dispatch_jobs_prepaid_amount_check
    CHECK (NOT prepaid OR (prepaid_cents IS NOT NULL AND prepaid_cents > 0));

COMMENT ON COLUMN dispatch_jobs.prepaid IS
  'Customer paid in full before the work — the subcontractor collects nothing at the door.';
COMMENT ON COLUMN dispatch_jobs.prepaid_cents IS
  'What the customer paid, in cents. Required when prepaid is true (CHECK enforces > 0).';
