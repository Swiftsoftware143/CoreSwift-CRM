-- 243_inbox_only_private_email.sql
--
-- WHY THIS EXISTS (measured 2026-12-01, live CoreSwift catalogue):
--   `plan_modules` for the `inbox` plan had `enabled = true` on the `helpdesk` MODULE, so the $1
--   standalone-mailbox plan advertised and opened the helpdesk (tickets, knowledge base, customer
--   portal) that the $29+ plans sell. The `private_email` module was its second enabled grant, i.e.
--   the $1 plan carried 2 modules where its brief allows exactly 1.
--
--   The cause is a wrong VALUE in an already-applied file, not a missing feature:
--   `173_helpdesk_module_gate.sql` step 3 writes
--       SELECT p.id, m.id, p.slug <> 'free'
--   while its own comment says "`inbox` is the $1 standalone mailbox and is not a desk, so it does
--   not get it either", and step 4 of the SAME file already refuses the `helpdesk_kb_learning`
--   FEATURE for inbox (`p.slug NOT IN ('free','inbox')`). The module arm and the feature arm
--   disagree, and the module arm is the one that opens the screens.
--
--   APPLIED FILES ARE NEVER EDITED (173 has run and `_sqlx_migrations` stores its checksum — editing
--   it would make the boot refuse to serve). So the correction lands here, idempotently, and proves
--   itself from the data at the end.
--
-- IDEMPOTENT: both statements are UPDATEs with no INSERT, so replaying this file cannot double-grant
-- anything and cannot touch a plan other than `inbox`.

-- 1. the module grant
UPDATE plan_modules pm
   SET enabled = false
  FROM plans p, modules m
 WHERE pm.plan_id = p.id
   AND pm.module_id = m.id
   AND p.slug = 'inbox'
   AND m.key = 'helpdesk';

-- 2. the feature grant (173 already set this false; restated so a later plan edit cannot leave the
--    module off and the feature on — the gate reads the feature row on its own path).
UPDATE plan_module_features pf
   SET enabled = false
  FROM plans p, module_features f
 WHERE pf.plan_id = p.id
   AND pf.module_feature_id = f.id
   AND p.slug = 'inbox'
   AND f.key = 'helpdesk_kb_learning';

-- 3. prove it from the data — the inbox plan grants `private_email` and nothing else.
DO $$
DECLARE
    granted text;
BEGIN
    SELECT string_agg(m.key, ',' ORDER BY m.key)
      INTO granted
      FROM plan_modules pm
      JOIN plans p ON p.id = pm.plan_id
      JOIN modules m ON m.id = pm.module_id
     WHERE p.slug = 'inbox' AND pm.enabled;

    IF granted IS DISTINCT FROM 'private_email' THEN
        RAISE EXCEPTION 'inbox plan grants [%] — expected only private_email', COALESCE(granted, '(nothing)');
    END IF;

    IF NOT EXISTS (
        SELECT 1
          FROM plan_modules pm
          JOIN plans p ON p.id = pm.plan_id
          JOIN modules m ON m.id = pm.module_id
         WHERE p.slug = 'inbox' AND m.key = 'helpdesk' AND pm.enabled = false
    ) THEN
        RAISE EXCEPTION 'inbox/helpdesk assignment row is missing — the revoke did not land on a row';
    END IF;

    RAISE NOTICE 'inbox plan grants only private_email (helpdesk revoked)';
END $$;
