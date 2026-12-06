-- 264_users_one_account_per_email.sql — ONE EMAIL = ONE ACCOUNT (David, 2026-12-06, kanban t_3fc9a11a).
--
-- The measured problem: "Marcus Reed" ended up with TWO workspaces two hours apart because a signup
-- that looked failed was retried. A signup that appears to die (a dropped connection, a re-submitted
-- form) must never be able to mint a second account for the same human.
--
-- The schema already carried `users_email_key UNIQUE (email)` (migration 002), but that comparison is
-- CASE-SENSITIVE, so `MReed87@uberip.com` and `mreed87@uberip.com` were two different accounts to the
-- database while being one inbox to the person. This index closes that: the login identity is the
-- address's lower-case form, and the database itself refuses a second row for it.
--
-- The DO block is deliberate: if the live data already holds a case-insensitive duplicate, a bare
-- CREATE UNIQUE INDEX would stop the boot with a terse "could not create unique index" and the real
-- finding — WHICH addresses collide — would be buried. This names them and the count, so the operator
-- reads the actual duplicates rather than a constraint error. Measured on the live database before
-- writing this file: 0 duplicate groups (`select lower(email) ... having count(*)>1` -> 0 rows).
DO $$
DECLARE
    dup_groups int;
    dup_detail text;
BEGIN
    SELECT count(*), string_agg(lower(email) || ' x' || n, ', ')
      INTO dup_groups, dup_detail
      FROM (
            SELECT lower(email) AS email, count(*) AS n
              FROM users
             GROUP BY lower(email)
            HAVING count(*) > 1
           ) d;

    IF dup_groups > 0 THEN
        RAISE EXCEPTION
            'users holds % email address(es) that already have more than one account: %. '
            'Refusing to create the one-email-one-account index until those are merged or retired '
            'by name (kanban t_3fc9a11a).',
            dup_groups, dup_detail;
    END IF;
END $$;

-- Case-insensitive uniqueness. `IF NOT EXISTS` keeps a re-run harmless; the ledger still records the
-- file once, so a later database that already carries it (a restored dump) boots cleanly.
CREATE UNIQUE INDEX IF NOT EXISTS idx_users_email_lower ON users (lower(email));

COMMENT ON INDEX public.idx_users_email_lower IS
    'ONE EMAIL = ONE ACCOUNT: the login identity is the lower-case address, so a second account for '
    'the same inbox (whatever its capitals) is refused by the database, not only by a handler.';
