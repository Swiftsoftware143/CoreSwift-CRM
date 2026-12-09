-- 275_every_workspace_gets_the_rule_lists.sql — the lead-routing contract must hold in EVERY
-- workspace, not only in the workspaces that existed when the rules were seeded.
--
-- Why this exists (kanban t_95ed67fb, David 2026-12-08, docs/lead-capture-contract.md):
--   * Migration 269 turned the product master lists DYNAMIC and gave the tenants that existed then a
--     `Dead` list, but the only list a NEW workspace ever gets is `Master list` (the `tenants` trigger
--     from migration 123). A self-serve signup — and an older customer workspace such as BV Premiere
--     Products — therefore has NO `All Prospects` and NO `Dead` list, so a captured lead is tagged
--     `Prospect` and lands on no list at all: the customer sees an empty Lists screen and the
--     "Prospects" promise is false in their workspace.
--   * The same gap breaks item 4 of the contract (a portfolio lead written into the CLIENT workspace):
--     the tags are writeable there, but the lists that are supposed to follow them do not exist.
--
-- What this file does:
--   1. Replaces `ensure_master_list()` so a workspace is created with the full standard set: `Master
--      list` (static, the default capture list) plus every rule-driven list the product documents —
--      `All Prospects`, `All Customers`, `Dead`, `Onboarding`, `Trial Users`, `Demo Bookings`,
--      `CoreSwift Prospects`, `Custom Build Prospects` and one master list per product.
--   2. Backfills the same set into every existing workspace that lacks it (idempotent, guarded by name).
--   3. Repairs a standard-named list that exists but is still STATIC with no rule (the state migration
--      269 could not reach on a workspace created later): it becomes dynamic on its tag.
--   4. Seeds the lifecycle tags a human applies by hand (`Prospect`, `Customer`, `Dead`, `Onboarding`,
--      `Trial User`, `Demo Booked`) in every workspace, under a `Lifecycle` category, so the tag
--      picker can put somebody on `Dead` instead of the name being unreachable.
--   5. Makes membership TRUE immediately for every single-tag rule (same shape as 269 §5), so a list
--      created by this file lists the contacts that already carry its tag.
--
-- No schema change and no destructive statement: every insert is guarded, so the file is safe to
-- re-run and a live database that already has the rows changes nothing.
-- Applied by sqlx::migrate! (checksummed): never edit this file once it is applied.

-- ── 1. A new workspace is created with the standard rule lists ───────────────────────────────────
CREATE OR REPLACE FUNCTION ensure_master_list()
RETURNS TRIGGER AS $$
DECLARE
    rec RECORD;
BEGIN
    -- The default capture list, as before: every workspace starts with somewhere for a contact to
    -- land so the user never faces an empty Contacts screen.
    IF NOT EXISTS (
        SELECT 1 FROM lists WHERE tenant_id = NEW.id AND name = 'Master list'
    ) THEN
        INSERT INTO lists (id, tenant_id, name, description, list_type, is_active, created_at, updated_at)
        VALUES (gen_random_uuid(), NEW.id, 'Master list',
                'Default list - every contact lands here until you segment them',
                'static', true, now(), now());
    END IF;

    -- The rule-driven lists the lead-routing contract promises. Guarded by name so a workspace that
    -- already has one (or a user's own list of that name) is never duplicated.
    FOR rec IN
        SELECT * FROM (VALUES
            ('All Prospects',                 'Prospect',                'Rule-driven: every captured lead that is not already a customer.'),
            ('All Customers',                 'Customer',                'Rule-driven: everyone who has bought anything.'),
            ('Dead',                          'Dead',                    'Rule-driven: leads that will never buy (Churned is the same tag''s old name).'),
            ('Onboarding',                    'Onboarding',              'Rule-driven: everyone you are onboarding.'),
            ('Trial Users',                   'Trial User',              'Rule-driven: everyone on a trial.'),
            ('Demo Bookings',                 'Demo Booked',             'Rule-driven: everyone who has booked a demo.'),
            ('CoreSwift Prospects',           'CoreSwift Prospect',      'Rule-driven: everyone tagged CoreSwift Prospect.'),
            ('Custom Build Prospects',        'Custom Build Prospect',   'Rule-driven: everyone tagged Custom Build Prospect.'),
            ('FunnelSwift Master list',       'FunnelSwift Customer',    'Rule-driven: everyone tagged FunnelSwift Customer.'),
            ('IncentiveSwift Master list',    'IncentiveSwift Customer', 'Rule-driven: everyone tagged IncentiveSwift Customer.'),
            ('MissedCall Respondr Master list','MissedCall Customer',    'Rule-driven: everyone tagged MissedCall Customer.'),
            ('WorkflowSwift Master list',     'WorkflowSwift Customer',  'Rule-driven: everyone tagged WorkflowSwift Customer.')
        ) AS v(list_name, tag_name, description)
    LOOP
        IF NOT EXISTS (
            SELECT 1 FROM lists WHERE tenant_id = NEW.id AND name = rec.list_name
        ) THEN
            INSERT INTO lists (id, tenant_id, name, description, list_type, dynamic_rules, is_active)
            VALUES (gen_random_uuid(), NEW.id, rec.list_name, rec.description, 'dynamic',
                    jsonb_build_array(jsonb_build_object('field', 'tag', 'operator', 'equals',
                                                         'value', rec.tag_name)),
                    true);
        END IF;
    END LOOP;

    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trigger_auto_create_master_list ON tenants;
CREATE TRIGGER trigger_auto_create_master_list
    AFTER INSERT ON tenants
    FOR EACH ROW
    EXECUTE FUNCTION ensure_master_list();

-- ── 2. Backfill every existing workspace that lacks one ─────────────────────────────────────────
INSERT INTO lists (id, tenant_id, name, description, list_type, dynamic_rules, is_active)
SELECT gen_random_uuid(), t.id, v.list_name, v.description, 'dynamic',
       jsonb_build_array(jsonb_build_object('field', 'tag', 'operator', 'equals',
                                            'value', v.tag_name)),
       true
  FROM tenants t
 CROSS JOIN (VALUES
        ('All Prospects',                 'Prospect',                'Rule-driven: every captured lead that is not already a customer.'),
        ('All Customers',                 'Customer',                'Rule-driven: everyone who has bought anything.'),
        ('Dead',                          'Dead',                    'Rule-driven: leads that will never buy (Churned is the same tag''s old name).'),
        ('Onboarding',                    'Onboarding',              'Rule-driven: everyone you are onboarding.'),
        ('Trial Users',                   'Trial User',              'Rule-driven: everyone on a trial.'),
        ('Demo Bookings',                 'Demo Booked',             'Rule-driven: everyone who has booked a demo.'),
        ('CoreSwift Prospects',           'CoreSwift Prospect',      'Rule-driven: everyone tagged CoreSwift Prospect.'),
        ('Custom Build Prospects',        'Custom Build Prospect',   'Rule-driven: everyone tagged Custom Build Prospect.'),
        ('FunnelSwift Master list',       'FunnelSwift Customer',    'Rule-driven: everyone tagged FunnelSwift Customer.'),
        ('IncentiveSwift Master list',    'IncentiveSwift Customer', 'Rule-driven: everyone tagged IncentiveSwift Customer.'),
        ('MissedCall Respondr Master list','MissedCall Customer',    'Rule-driven: everyone tagged MissedCall Customer.'),
        ('WorkflowSwift Master list',     'WorkflowSwift Customer',  'Rule-driven: everyone tagged WorkflowSwift Customer.')
 ) AS v(list_name, tag_name, description)
 WHERE NOT EXISTS (
        SELECT 1 FROM lists l WHERE l.tenant_id = t.id AND l.name = v.list_name
 )
ON CONFLICT (tenant_id, name) DO NOTHING;

-- ── 3. A standard list that exists but is still STATIC becomes rule-driven ──────────────────────
-- Only a static list with no rules of its own is touched; a rule the operator configured is kept.
UPDATE lists l
   SET list_type = 'dynamic',
       dynamic_rules = jsonb_build_array(
                         jsonb_build_object('field', 'tag', 'operator', 'equals', 'value', v.tag_name)),
       description = COALESCE(l.description, v.description),
       updated_at = now()
  FROM (VALUES
        ('All Prospects',                 'Prospect',                'Rule-driven: every captured lead that is not already a customer.'),
        ('All Customers',                 'Customer',                'Rule-driven: everyone who has bought anything.'),
        ('Dead',                          'Dead',                    'Rule-driven: leads that will never buy (Churned is the same tag''s old name).'),
        ('Onboarding',                    'Onboarding',              'Rule-driven: everyone you are onboarding.'),
        ('Trial Users',                   'Trial User',              'Rule-driven: everyone on a trial.'),
        ('Demo Bookings',                 'Demo Booked',             'Rule-driven: everyone who has booked a demo.'),
        ('CoreSwift Prospects',           'CoreSwift Prospect',      'Rule-driven: everyone tagged CoreSwift Prospect.'),
        ('Custom Build Prospects',        'Custom Build Prospect',   'Rule-driven: everyone tagged Custom Build Prospect.'),
        ('FunnelSwift Master list',       'FunnelSwift Customer',    'Rule-driven: everyone tagged FunnelSwift Customer.'),
        ('IncentiveSwift Master list',    'IncentiveSwift Customer', 'Rule-driven: everyone tagged IncentiveSwift Customer.'),
        ('MissedCall Respondr Master list','MissedCall Customer',    'Rule-driven: everyone tagged MissedCall Customer.'),
        ('WorkflowSwift Master list',     'WorkflowSwift Customer',  'Rule-driven: everyone tagged WorkflowSwift Customer.')
       ) AS v(list_name, tag_name, description)
 WHERE l.name = v.list_name
   AND l.list_type = 'static'
   AND (l.dynamic_rules IS NULL OR l.dynamic_rules = '[]'::jsonb);

-- ── 4. The lifecycle tags a human applies by hand ───────────────────────────────────────────────
-- `Prospect` is also created on capture; these exist so the tag picker can express the lifecycle
-- (notably `Dead`) in a workspace that has never seen one, instead of the state being unreachable.
INSERT INTO tag_categories (id, tenant_id, name, color)
SELECT gen_random_uuid(), t.id, 'Lifecycle', '#16A34A'
  FROM tenants t
ON CONFLICT (tenant_id, name) DO NOTHING;

INSERT INTO tags (id, tenant_id, name, color, category_id, description)
SELECT gen_random_uuid(), t.id, v.tag_name, v.color, tc.id, v.description
  FROM tenants t
 CROSS JOIN (VALUES
        ('Prospect',    '#16A34A', 'A captured lead that has not bought yet (the All Prospects rule).'),
        ('Customer',    '#2563EB', 'Someone who has bought (the All Customers rule).'),
        ('Dead',        '#6B7280', 'A lead that will never buy (the Dead list rule; Churned is an alias).'),
        ('Onboarding',  '#7C3AED', 'Someone you are onboarding.'),
        ('Trial User',  '#0891B2', 'Someone on a trial.'),
        ('Demo Booked', '#D97706', 'Someone who has booked a demo.')
     ) AS v(tag_name, color, description)
  JOIN tag_categories tc ON tc.tenant_id = t.id AND tc.name = 'Lifecycle'
 WHERE NOT EXISTS (
        SELECT 1 FROM tags x WHERE x.tenant_id = t.id AND lower(btrim(x.name)) = lower(v.tag_name)
 )
ON CONFLICT (tenant_id, name) DO NOTHING;

-- ── 5. Membership is TRUE now, not on the next tag write ────────────────────────────────────────
-- Same shape as migration 269 §5: only the single-tag rule, which is every rule this file writes.
INSERT INTO list_members (id, list_id, contact_id, tenant_id, added_manually)
SELECT gen_random_uuid(), l.id, c.id, l.tenant_id, false
  FROM lists l
  JOIN tags t
    ON t.tenant_id = l.tenant_id
   AND lower(btrim(t.name)) = lower(btrim(l.dynamic_rules -> 0 ->> 'value'))
  JOIN tag_assignments ta
    ON ta.tag_id = t.id
   AND ta.tenant_id = l.tenant_id
   AND ta.entity_type = 'contact'
  JOIN contacts c
    ON c.id = ta.entity_id
   AND c.tenant_id = l.tenant_id
   AND COALESCE(c.is_active, true) = true
 WHERE l.list_type = 'dynamic'
   AND l.is_active = true
   AND jsonb_typeof(l.dynamic_rules) = 'array'
   AND jsonb_array_length(l.dynamic_rules) = 1
   AND l.dynamic_rules -> 0 ->> 'field' = 'tag'
   AND lower(btrim(l.dynamic_rules -> 0 ->> 'operator')) IN ('equals', 'is', '=')
ON CONFLICT (list_id, contact_id) DO NOTHING;
