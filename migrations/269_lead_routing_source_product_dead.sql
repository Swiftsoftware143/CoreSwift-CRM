-- 269_lead_routing_source_product_dead.sql — lead routing: source vocabulary, Dead list, dynamic product lists.
--
-- Why this exists (kanban t_7da77ddf, David 2026-12-08). The CRM already had rule-driven lists
-- ('All Customers' = tag Customer, 'Churned' = tag Churned, 'Onboarding' = tag Onboarding) and the
-- product tags existed ('FunnelSwift Customer', 'FunnelSwift Prospect', …), but:
--   * `contacts.source` held free text and was empty on most rows (`inbound_email`, `funnelswift`,
--     `xride-dispatch`, …), so "who came from Facebook?" could not be a list;
--   * the product "Master" lists were STATIC, so a purchase never put anybody on them;
--   * there was no Dead list — only a 'Churned' spelling beside the vocabulary the owner asked for.
--
-- This migration only writes DATA (no schema change):
--   1. `Churned` → `Dead` IN PLACE (the tag id is kept, so every historical assignment follows the
--      rename; code accepts 'Churned' as an alias, so no third spelling can be minted).
--   2. the 'Churned' list becomes the 'Dead' list, driven by tag `Dead`;
--   3. every product master list becomes DYNAMIC on that product's `<Product> Customer` tag, and
--      'CoreSwift Prospects' on `CoreSwift Prospect`;
--   4. legacy `contacts.source` values are mapped onto the one vocabulary and given their
--      `Source: <Label>` tag, and the owner workspace is seeded with the full closed vocabulary so
--      the tag picker offers it.
-- It is idempotent: re-running changes nothing (every write is guarded or ON CONFLICT DO NOTHING).

-- ── 1. One lifecycle end: Dead (Churned is an alias, not a second state) ─────────────────────────
UPDATE tags t
   SET name = 'Dead',
       description = COALESCE(t.description, 'A lead that will never buy. Churned is an accepted alias.'),
       updated_at = now()
 WHERE lower(btrim(t.name)) = 'churned'
   AND NOT EXISTS (
        SELECT 1 FROM tags d
         WHERE d.tenant_id = t.tenant_id AND lower(btrim(d.name)) = 'dead'
   );

-- ── 2. The Dead list, driven by the Dead tag ─────────────────────────────────────────────────────
UPDATE lists l
   SET name = 'Dead',
       list_type = 'dynamic',
       description = COALESCE(l.description, 'Leads that will never buy (the Dead tag; Churned is its alias).'),
       dynamic_rules = jsonb_build_array(
                         jsonb_build_object('field', 'tag', 'operator', 'equals', 'value', 'Dead')),
       updated_at = now()
 WHERE lower(btrim(l.name)) = 'churned'
   AND NOT EXISTS (
        SELECT 1 FROM lists d
         WHERE d.tenant_id = l.tenant_id AND lower(btrim(d.name)) = 'dead'
   );

-- A tenant whose tag was renamed but had no 'Churned' list still gets its Dead list.
INSERT INTO lists (id, tenant_id, name, description, list_type, dynamic_rules, member_count, is_active)
SELECT uuid_generate_v4(), t.tenant_id, 'Dead',
       'Leads that will never buy (the Dead tag; Churned is its alias).',
       'dynamic',
       jsonb_build_array(jsonb_build_object('field', 'tag', 'operator', 'equals', 'value', 'Dead')),
       0, true
  FROM tags t
 WHERE lower(btrim(t.name)) = 'dead'
   AND NOT EXISTS (
        SELECT 1 FROM lists l
         WHERE l.tenant_id = t.tenant_id AND lower(btrim(l.name)) = 'dead'
   );

-- ── 3. Product master lists become rule-driven on the product's Customer tag ─────────────────────
-- The product NAME on the list is not always the tag prefix ('MissedCall Respondr Master list'
-- carries 'MissedCall Customer'), so the mapping is explicit. 'CoreSwift Prospects' is a prospect
-- list and is driven by the prospect tag, not the customer one.
UPDATE lists l
   SET list_type = 'dynamic',
       dynamic_rules = jsonb_build_array(
                         jsonb_build_object('field', 'tag', 'operator', 'equals', 'value', m.tag)),
       description = COALESCE(l.description,
                              'Rule-driven: everyone tagged ' || m.tag || '.'),
       updated_at = now()
  FROM (VALUES
          ('FunnelSwift Master list',        'FunnelSwift Customer'),
          ('IncentiveSwift Master list',     'IncentiveSwift Customer'),
          ('MissedCall Respondr Master list','MissedCall Customer'),
          ('WorkflowSwift Master list',      'WorkflowSwift Customer'),
          ('CoreSwift Prospects',            'CoreSwift Prospect')
       ) AS m(list_name, tag)
 WHERE lower(btrim(l.name)) = lower(btrim(m.list_name))
   AND EXISTS (
        SELECT 1 FROM tags t
         WHERE t.tenant_id = l.tenant_id AND lower(btrim(t.name)) = lower(btrim(m.tag))
   );

-- ── 4. One source vocabulary in the data ────────────────────────────────────────────────────────
-- Every legacy spelling this database held is mapped to its canonical label. A value that is
-- already canonical ('Source: …') is left exactly as it is.
UPDATE contacts c
   SET source = CASE
         WHEN lower(btrim(c.source)) IN ('inbound_email', 'inbound email', 'inbound', 'email', 'mail')
              THEN 'Source: Inbound Email'
         WHEN lower(btrim(c.source)) = 'booking' THEN 'Source: Booking'
         WHEN lower(btrim(c.source)) IN ('csv', 'import') THEN 'Source: Import'
         WHEN lower(btrim(c.source)) = 'facebook' THEN 'Source: Facebook'
         WHEN lower(btrim(c.source)) = 'google' THEN 'Source: Google'
         WHEN lower(btrim(c.source)) = 'qr' THEN 'Source: QR'
         -- The app-attribution slugs a spoke used to store in this column. Which app captured the
         -- lead stays in metadata.source_app; the CHANNEL was the web.
         WHEN lower(btrim(c.source)) IN ('funnelswift', 'incentiveswift', 'adaswift-signup',
                                         'adaswift', 'workflowswift', 'xride-dispatch',
                                         'missedcallrespondr', 'multidirectory')
              THEN 'Source: Web-to-Lead'
         ELSE c.source
       END,
       updated_at = now()
 WHERE c.source IS NOT NULL
   AND btrim(c.source) <> ''
   AND c.source NOT LIKE 'Source:%';

-- 4a. The 'Source' tag category, in every tenant that now holds a source value.
INSERT INTO tag_categories (id, tenant_id, name, color)
SELECT uuid_generate_v4(), x.tenant_id, 'Source', '#0891B2'
  FROM (SELECT DISTINCT tenant_id FROM contacts WHERE source LIKE 'Source:%') x
ON CONFLICT (tenant_id, name) DO NOTHING;

-- 4b. The tag itself, one per distinct source in that tenant.
INSERT INTO tags (id, tenant_id, name, color, category_id)
SELECT uuid_generate_v4(), x.tenant_id, x.source, '#0891B2', tc.id
  FROM (SELECT DISTINCT tenant_id, source FROM contacts WHERE source LIKE 'Source:%') x
  JOIN tag_categories tc ON tc.tenant_id = x.tenant_id AND tc.name = 'Source'
ON CONFLICT (tenant_id, name) DO NOTHING;

-- 4c. Attach the tag to the contact that carries the value, so a source list is true immediately.
INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id)
SELECT uuid_generate_v4(), t.id, 'contact', c.id, c.tenant_id
  FROM contacts c
  JOIN tags t ON t.tenant_id = c.tenant_id AND t.name = c.source
 WHERE c.source LIKE 'Source:%'
ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING;

-- 4d. Seed the full closed vocabulary in the OWNER's own workspace, so the tag picker offers one
-- spelling of every channel rather than the ones that happen to have been used once.
INSERT INTO tag_categories (id, tenant_id, name, color)
SELECT uuid_generate_v4(), t.id, 'Source', '#0891B2'
  FROM tenants t
 WHERE t.slug = 'swiftsoftware'
ON CONFLICT (tenant_id, name) DO NOTHING;

INSERT INTO tags (id, tenant_id, name, color, category_id)
SELECT uuid_generate_v4(), t.id, 'Source: ' || v.label, '#0891B2', tc.id
  FROM tenants t
  CROSS JOIN (VALUES
      ('Facebook'), ('Instagram'), ('Google'), ('LinkedIn'), ('TikTok'), ('YouTube'), ('QR'),
      ('Web-to-Lead'), ('Import'), ('Inbound Email'), ('Booking'), ('Purchase'), ('Referral'),
      ('Manual'), ('API'), ('Other')
  ) AS v(label)
  JOIN tag_categories tc ON tc.tenant_id = t.id AND tc.name = 'Source'
 WHERE t.slug = 'swiftsoftware'
ON CONFLICT (tenant_id, name) DO NOTHING;

-- ── 5. Make every tag-driven list's membership TRUE now, not on the next tag write ───────────────
-- The app refreshes dynamic lists on every tag write; this seeds the members (and the member_count
-- trigger follows each insert) for lists whose single rule is a tag, so a renamed/re-ruled list does
-- not sit at zero until somebody edits a contact. Only the single-tag rule shape is handled; any
-- more complex rule is left to the evaluator.
INSERT INTO list_members (id, list_id, contact_id, tenant_id, added_manually)
SELECT uuid_generate_v4(), l.id, c.id, l.tenant_id, false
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
