-- 252_sales_link_contacts.sql
--
-- LINK SALES TO THE PERSON WHO BOUGHT THEM (kanban t_939b2e68).
--
-- MEASURED ON THE LIVE DB, 2026-12-02: booking_orders 7 rows / 6 with no contact_id; opportunities
-- 10 rows / 9 with no contact. Everything that feeds lifetime value requires a contact, so a sale with
-- nobody on it is silently excluded from every lifetime figure — a number that looks authoritative and
-- is wrong in the safe-looking direction. David's rule: report it rather than hide it.
--
-- WHAT THIS MIGRATION DOES
--   1. Records ON THE ROW how a sale came to name its person: `linked_by` ('email' | 'phone' |
--      'operator' | 'original_order'), `linked_at`, and `linked_evidence` (the exact address or number
--      that matched, so an operator can audit a link instead of trusting it). Additive only.
--   2. Performs ONE deterministic backfill of the rows that already exist: an order whose email — or,
--      only when the email matches nobody, whose phone — equals exactly ONE contact in its own
--      workspace gets that contact. NO fuzzy matching, no name matching, no guessing: a wrong link
--      corrupts two customers' numbers at once, so zero or several matches stays unlinked.
--   3. NEVER uses a harness/reserved address as evidence. The live census turned one up: an order for
--      `held-proof@example.invalid` whose phone happens to match one contact ("Mapping Check", an
--      unrelated integration-check account). Linking it would have put a probe booking on a real
--      account's lifetime number. The reserved-domain arm is spelled out below; every FUTURE link goes
--      through `crate::sales_linkage`, which reuses the fleet's one definition
--      (`security::probe_addr::synthetic_requester`) and so also catches local-part prefixes and
--      synthetic names that SQL cannot see.
--
-- WHY COLUMNS AND NOT JUST A JOIN. The link is an OPERATOR-VISIBLE FACT ("this sale is this person"),
-- not a view. Later work has to be able to tell an order that never named anybody from one that was
-- linked by email, and a re-link must not silently overwrite a link a human made.
--
-- IDEMPOTENT: every arm is guarded on `contact_id IS NULL` and every DDL statement is IF NOT EXISTS,
-- so re-running this file (a fresh install replays the whole ledger) changes nothing.

-- ── 1. the record of the link ────────────────────────────────────────────────────────────────────
ALTER TABLE booking_orders
    ADD COLUMN IF NOT EXISTS linked_by text,
    ADD COLUMN IF NOT EXISTS linked_at timestamptz,
    ADD COLUMN IF NOT EXISTS linked_evidence text;

ALTER TABLE opportunities
    ADD COLUMN IF NOT EXISTS linked_by text,
    ADD COLUMN IF NOT EXISTS linked_at timestamptz,
    ADD COLUMN IF NOT EXISTS linked_evidence text;

ALTER TABLE slot_bookings
    ADD COLUMN IF NOT EXISTS linked_by text,
    ADD COLUMN IF NOT EXISTS linked_at timestamptz,
    ADD COLUMN IF NOT EXISTS linked_evidence text;

COMMENT ON COLUMN booking_orders.linked_by IS
    'How this order came to name its contact: email | phone (deterministic match), operator (chosen by a person), original_order (a rebooking carries its parent). NULL means it named nobody.';
COMMENT ON COLUMN booking_orders.linked_evidence IS
    'The exact address or number that matched, for auditing a link. Never a guessed value.';
COMMENT ON COLUMN opportunities.linked_by IS
    'How this deal came to name its contact. NULL means it names nobody (a lead-feed quote carries no person).';

-- The unlinked row is the one every lifetime figure has to disclose, so it gets its own partial index:
-- the disclosure is read on the same request as the figure.
CREATE INDEX IF NOT EXISTS idx_booking_orders_unlinked
    ON booking_orders (tenant_id) WHERE contact_id IS NULL;
CREATE INDEX IF NOT EXISTS idx_opportunities_unlinked
    ON opportunities (tenant_id) WHERE contact_id IS NULL;
-- Matching phone numbers is done on digits only, so the index is on the same expression.
CREATE INDEX IF NOT EXISTS idx_contacts_tenant_phone_digits
    ON contacts (tenant_id, regexp_replace(phone, '[^0-9]', '', 'g'))
    WHERE phone IS NOT NULL;

-- ── 2. the one-time deterministic backfill ───────────────────────────────────────────────────────
--
-- Order of evidence, per row, and nothing else:
--   * the order's email matches EXACTLY ONE contact in the same workspace  -> link, by 'email';
--   * the email matches NOBODY and the order's phone (10+ digits) matches EXACTLY ONE contact
--                                                                          -> link, by 'phone';
--   * two or more matches on either  -> ambiguous, LEFT UNLINKED (reported, never guessed);
--   * a harness/reserved address      -> LEFT UNLINKED whatever else matches.
WITH resolved AS (
    SELECT b.id,
           b.customer_email,
           b.phone,
           -- The fleet's reserved class (kept in step with security::probe_addr::FLEET_HARNESS_DOMAINS).
           (split_part(lower(btrim(coalesce(b.customer_email, ''))), '@', 2) IN
                ('swiftsoftware.dev', 'swiftsoftware.net', 'swiftsoftware.local', 'local.coreswift',
                 'example.invalid', 'example.com', 'example.net', 'example.org', 'invalid', 'test')
            OR split_part(lower(btrim(coalesce(b.customer_email, ''))), '@', 2) LIKE '%.swiftsoftware.dev'
            OR split_part(lower(btrim(coalesce(b.customer_email, ''))), '@', 2) LIKE '%.example.invalid'
            OR split_part(lower(btrim(coalesce(b.customer_email, ''))), '@', 2) LIKE '%.example.com'
            OR split_part(lower(btrim(coalesce(b.customer_email, ''))), '@', 2) LIKE '%.example.net'
            OR split_part(lower(btrim(coalesce(b.customer_email, ''))), '@', 2) LIKE '%.example.org')
                AS synthetic,
           e.hits AS email_hits, e.one_id AS email_id,
           p.hits AS phone_hits, p.one_id AS phone_id
      FROM booking_orders b
      LEFT JOIN LATERAL (
          SELECT count(*)::int AS hits, (array_agg(c.id))[1] AS one_id
            FROM contacts c
           WHERE c.tenant_id = b.tenant_id
             AND c.email IS NOT NULL
             AND b.customer_email IS NOT NULL
             AND lower(c.email) = lower(btrim(b.customer_email))
      ) e ON TRUE
      LEFT JOIN LATERAL (
          SELECT count(*)::int AS hits, (array_agg(c.id))[1] AS one_id
            FROM contacts c
           WHERE c.tenant_id = b.tenant_id
             AND c.phone IS NOT NULL
             AND b.phone IS NOT NULL
             AND length(regexp_replace(b.phone, '[^0-9]', '', 'g')) >= 10
             AND regexp_replace(c.phone, '[^0-9]', '', 'g')
                 = regexp_replace(b.phone, '[^0-9]', '', 'g')
      ) p ON TRUE
     WHERE b.contact_id IS NULL
)
UPDATE booking_orders b
   SET contact_id      = CASE WHEN r.email_hits = 1 THEN r.email_id
                              WHEN r.email_hits = 0 AND r.phone_hits = 1 THEN r.phone_id END,
       linked_by       = CASE WHEN r.email_hits = 1 THEN 'email'
                              WHEN r.email_hits = 0 AND r.phone_hits = 1 THEN 'phone' END,
       linked_evidence = CASE WHEN r.email_hits = 1 THEN lower(btrim(r.customer_email))
                              WHEN r.email_hits = 0 AND r.phone_hits = 1 THEN btrim(r.phone) END,
       linked_at       = now()
  FROM resolved r
 WHERE b.id = r.id
   AND NOT r.synthetic
   AND (r.email_hits = 1 OR (r.email_hits = 0 AND r.phone_hits = 1));

-- Slot bookings carry the same three fields (contact_email / contact_phone) and the same rule.
WITH resolved AS (
    SELECT s.id,
           s.contact_email,
           s.contact_phone,
           (split_part(lower(btrim(coalesce(s.contact_email, ''))), '@', 2) IN
                ('swiftsoftware.dev', 'swiftsoftware.net', 'swiftsoftware.local', 'local.coreswift',
                 'example.invalid', 'example.com', 'example.net', 'example.org', 'invalid', 'test')
            OR split_part(lower(btrim(coalesce(s.contact_email, ''))), '@', 2) LIKE '%.swiftsoftware.dev'
            OR split_part(lower(btrim(coalesce(s.contact_email, ''))), '@', 2) LIKE '%.example.invalid'
            OR split_part(lower(btrim(coalesce(s.contact_email, ''))), '@', 2) LIKE '%.example.com'
            OR split_part(lower(btrim(coalesce(s.contact_email, ''))), '@', 2) LIKE '%.example.net'
            OR split_part(lower(btrim(coalesce(s.contact_email, ''))), '@', 2) LIKE '%.example.org')
                AS synthetic,
           e.hits AS email_hits, e.one_id AS email_id,
           p.hits AS phone_hits, p.one_id AS phone_id
      FROM slot_bookings s
      LEFT JOIN LATERAL (
          SELECT count(*)::int AS hits, (array_agg(c.id))[1] AS one_id
            FROM contacts c
           WHERE c.tenant_id = s.tenant_id
             AND c.email IS NOT NULL
             AND s.contact_email IS NOT NULL
             AND lower(c.email) = lower(btrim(s.contact_email))
      ) e ON TRUE
      LEFT JOIN LATERAL (
          SELECT count(*)::int AS hits, (array_agg(c.id))[1] AS one_id
            FROM contacts c
           WHERE c.tenant_id = s.tenant_id
             AND c.phone IS NOT NULL
             AND s.contact_phone IS NOT NULL
             AND length(regexp_replace(s.contact_phone, '[^0-9]', '', 'g')) >= 10
             AND regexp_replace(c.phone, '[^0-9]', '', 'g')
                 = regexp_replace(s.contact_phone, '[^0-9]', '', 'g')
      ) p ON TRUE
     WHERE s.contact_id IS NULL
)
UPDATE slot_bookings s
   SET contact_id      = CASE WHEN r.email_hits = 1 THEN r.email_id
                              WHEN r.email_hits = 0 AND r.phone_hits = 1 THEN r.phone_id END,
       linked_by       = CASE WHEN r.email_hits = 1 THEN 'email'
                              WHEN r.email_hits = 0 AND r.phone_hits = 1 THEN 'phone' END,
       linked_evidence = CASE WHEN r.email_hits = 1 THEN lower(btrim(r.contact_email))
                              WHEN r.email_hits = 0 AND r.phone_hits = 1 THEN btrim(r.contact_phone) END,
       linked_at       = now()
  FROM resolved r
 WHERE s.id = r.id
   AND NOT r.synthetic
   AND (r.email_hits = 1 OR (r.email_hits = 0 AND r.phone_hits = 1));

-- OPPORTUNITIES ARE NOT BACKFILLED, and that is the honest answer rather than an omission: the table
-- has NO email and NO phone column. A deal's only identity is a name (on this box, quote titles from
-- the lead feed such as 'XRide 4-hour window: Tampa to Tampa'). Matching a person on a name is exactly
-- the fuzzy guess this card forbids, so an unlinked deal stays unlinked and is REPORTED as one that
-- nobody can be credited for. The door that closes a deal now refuses to do it silently (see
-- `sales_linkage::deal_refusal`), which is the same class of fix one step earlier.
