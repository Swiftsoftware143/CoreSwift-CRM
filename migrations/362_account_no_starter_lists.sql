-- Migration 362 — a new account is minted EMPTY (kanban t_e17a40cb).
--
-- David 2026-12-28: the 13-list scaffold minted for every account was scaffolding, not audiences —
-- 8 of 9 accounts carried the software-vendor master lists they can never use. The governing rule
-- (2026-12-28 11:43, superseding the account-type default idea): per-account setup is NOT hard
-- coded. The code ships only the machinery — a brand-new account has NO lists and ONE tag ('hot'),
-- its owner creates lists and tags from the account's own Lists and Tags screens, and optional
-- industry presets are only a suggestion the user accepts or edits.
--
-- 1. STOP MINTING: the tenant-insert trigger `ensure_master_list()` (migrations 123 and 275) is
--    dropped, so `INSERT INTO tenants` creates no lists for any account — not the software-vendor
--    lists, not the generic audience lists. Nothing is deleted: every existing list row, its
--    memberships and its welcome rules stay exactly as they are.
-- 2. VOCABULARY REPAIR (not a delete): the two self-serve signups that supplied no account name
--    were auto-named "<First Last>'s Workspace"; the account takes its owner's own name. Any
--    default workspace row still called "My Workspace" takes its account's own name, so the
--    console header shows the account's name instead of a placeholder.
--
-- Reversible: migration 275 holds the trigger text (re-run its CREATE OR REPLACE FUNCTION and
-- CREATE TRIGGER to restore the scaffold for future tenants), and the old names are one row each.

DROP TRIGGER IF EXISTS trigger_auto_create_master_list ON tenants;
DROP FUNCTION IF EXISTS ensure_master_list();

DO $$
DECLARE
    r       record;
    v_name  text;
BEGIN
    FOR r IN
        SELECT t.id, t.name
          FROM tenants t
         WHERE t.name LIKE '%''s Workspace'
    LOOP
        SELECT btrim(u.name) INTO v_name
          FROM users u
         WHERE u.tenant_id = r.id AND btrim(COALESCE(u.name, '')) <> ''
         ORDER BY u.created_at
         LIMIT 1;
        IF v_name IS NOT NULL AND btrim(v_name) <> '' THEN
            UPDATE tenants SET name = v_name, updated_at = NOW() WHERE id = r.id;
            UPDATE workspaces w
               SET name = v_name, updated_at = NOW()
             WHERE w.tenant_id = r.id
               AND lower(btrim(w.name)) = 'my workspace'
               AND NOT EXISTS (
                   SELECT 1 FROM workspaces o
                    WHERE o.tenant_id = r.id AND o.id <> w.id
                      AND lower(btrim(o.name)) = lower(v_name));
        END IF;
    END LOOP;
END $$;

-- A default workspace row still named with the placeholder takes its account's own name (the
-- header reads the workspace name, so "My Workspace" was on screen instead of the account name).
UPDATE workspaces w
   SET name = t.name, updated_at = NOW()
  FROM tenants t
 WHERE t.id = w.tenant_id
   AND lower(btrim(w.name)) = 'my workspace'
   AND NOT EXISTS (
       SELECT 1 FROM workspaces o
        WHERE o.tenant_id = w.tenant_id AND o.id <> w.id
          AND lower(btrim(o.name)) = lower(btrim(t.name)));
