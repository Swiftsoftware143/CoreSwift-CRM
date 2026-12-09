-- CHOOSING AN ADDRESS IS AN ONBOARDING STEP, NOT A SILENT DEFAULT (David, 2026-12-09).
--
-- Every workspace already gets an address minted for it (`calendar_hosts`, and one per workspace in
-- `workspace_hosts`). That default is a PLACEHOLDER: it was derived from the account slug and nobody
-- ever looked at it, so an account could print a link nobody chose. From now on the owner must CHOOSE
-- the address before they can build anything public (calendar, campaign), and `confirmed_at` is the
-- only durable record of that choice.
--
-- NULL  = minted, never chosen: the address still RESOLVES (nothing breaks for an old link) but the
--         buildable surfaces refuse with a sentence that names the step.
-- value = the owner picked this name (or renamed it later); the guard opens.
--
-- BACKFILL: every address that is already in service is grandfathered, because its owner has been
-- handing that link out in the real world. A migration must never lock a live customer out of their
-- own account.
ALTER TABLE calendar_hosts
    ADD COLUMN IF NOT EXISTS confirmed_at timestamptz;

ALTER TABLE workspace_hosts
    ADD COLUMN IF NOT EXISTS confirmed_at timestamptz;

COMMENT ON COLUMN calendar_hosts.confirmed_at IS
    'When the owner chose this address at onboarding. NULL = minted placeholder, never chosen: public build surfaces refuse until it is set.';
COMMENT ON COLUMN workspace_hosts.confirmed_at IS
    'When the owner chose this workspace address. NULL = minted placeholder, never chosen.';

-- The cut-off is a FIXED instant, not `now()`: a placeholder minted tomorrow must stay unconfirmed
-- even if this file is ever re-run by hand, so the backfill cannot confirm an address nobody chose.
UPDATE calendar_hosts
   SET confirmed_at = created_at
 WHERE confirmed_at IS NULL
   AND created_at < timestamptz '2026-12-09 13:00:00+00';

UPDATE workspace_hosts
   SET confirmed_at = created_at
 WHERE confirmed_at IS NULL
   AND created_at < timestamptz '2026-12-09 13:00:00+00';
