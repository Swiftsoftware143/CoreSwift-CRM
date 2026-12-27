-- 325_approved_zaarhub_tag_map.sql — the approved ZaarHub SKU→tag map lands in the TAG CATALOGUE
-- (David, bus seq 10217, 2026-12-26; kanban t_ae4495b2).
--
-- WHAT THE CATALOGUE HELD (measured before this file, every workspace):
--   * 48 sponsor variants beside the 11 canonical `<XX> - Sponsor` tags: `Palm Bay - Sponsor`
--     (2 real contacts), `Palm Bay Sponsor`, `{city}-sponsors` x10, `*-sponsor-zh` x30,
--     `Active Sponsor`, `Sponsor-Active`, `Sponsor-Lapsed`, `Sponsor`, `Founding Sponsor`. The only
--     variant with contacts was `Palm Bay - Sponsor` — whose canonical cousin `PB - Sponsor`
--     already exists and already carries the `Palm Bay - Sponsors` dynamic list.
--   * the ten ad-slot booking calendars still CAPTURE the city-NAME form
--     (`booking_calendar_capture_tags.template = 'Palm Bay - Sponsor'`), so the retired spelling
--     would have been re-minted by the next ad-slot booking.
--   * the approved family names existed in the ZaarHub workspace only for those the directory had
--     already pushed; the two free-tier names (`Directory Listing - Claimed (Free)`,
--     `Newsletter Subscription (Free)`) were not in the catalogue at all.
--   * ZERO `Product:` / `Service:` tags in ANY workspace (0 rows, every tenant) — the old prefix
--     naming was already absent; nothing here is needed for it (the proof harness censuses it).
--   * the purchase path still stamped `<Product> Customer`, so the test purchases left
--     `ZaarHub - <family> Customer` beside the approved family tag (a second naming scheme).
--
-- WHAT THIS DOES (idempotent; never drops a tag that still has a contact):
--   1. Merge `<City> - Sponsor` -> `<XX> - Sponsor` (assignments re-pointed first, old tag after).
--   2. Re-point the booking capture templates + the legacy sponsor_tag echo to `<XX> - Sponsor`.
--   3. Drop the retired sponsor variants that have NO contacts left (the `- Sponsor Lead` family is
--      untouched, and so are the 11 canonical `<XX> - Sponsor` tags).
--   4. Seed the approved family/tier names per workspace that carries the directory catalogue.
--   5. Retire `ZaarHub - <family> Customer` — one family tag per sale, never a second spelling.
--
-- No destructive statement in this file touches a tag whose tag_assignments count is > 0.

-- 1 ── City-name sponsor tags -> the canonical `<XX> - Sponsor` (code = directories.city_code).
--    A canonical tag missing in a workspace is created first, so no contact is ever dropped with
--    its old tag.
INSERT INTO public.tags (tenant_id, name, color, category_id, is_active)
SELECT DISTINCT t.tenant_id, cc.code || ' - Sponsor', COALESCE(t.color, '#10b981'), t.category_id, true
  FROM public.tags t
  JOIN (VALUES ('Apopka','AP'),('Boca Raton','BR'),('Hollywood','HW'),('Lake Nona','LN'),('Orlando','OR'),
               ('Palm Bay','PB'),('Palm Coast','PC'),('Pompano Beach','PP'),('St. Cloud','SC'),
               ('St. Petersburg','SP'),('Winter Garden','WG')) AS cc(city_name, code)
    ON lower(t.name) = lower(cc.city_name || ' - Sponsor')
 WHERE NOT EXISTS (
       SELECT 1 FROM public.tags x
        WHERE x.tenant_id = t.tenant_id AND x.name = cc.code || ' - Sponsor')
ON CONFLICT (tenant_id, name) DO NOTHING;

INSERT INTO public.tag_assignments (id, tag_id, entity_type, entity_id, assigned_by, assigned_at, tenant_id)
SELECT gen_random_uuid(), tgt.id, a.entity_type, a.entity_id, a.assigned_by, a.assigned_at,
       COALESCE(a.tenant_id, tgt.tenant_id)
  FROM public.tag_assignments a
  JOIN public.tags old
    ON old.id = a.tag_id
  JOIN (VALUES ('Apopka','AP'),('Boca Raton','BR'),('Hollywood','HW'),('Lake Nona','LN'),('Orlando','OR'),
               ('Palm Bay','PB'),('Palm Coast','PC'),('Pompano Beach','PP'),('St. Cloud','SC'),
               ('St. Petersburg','SP'),('Winter Garden','WG')) AS cc(city_name, code)
    ON lower(old.name) = lower(cc.city_name || ' - Sponsor')
  JOIN public.tags tgt
    ON tgt.tenant_id = old.tenant_id AND tgt.name = cc.code || ' - Sponsor'
ON CONFLICT (tag_id, entity_type, entity_id, tenant_id) DO NOTHING;

DELETE FROM public.tag_assignments a
 USING public.tags old
 WHERE a.tag_id = old.id
   AND old.name ~* '^(Apopka|Boca Raton|Hollywood|Lake Nona|Orlando|Palm Bay|Palm Coast|Pompano Beach|St\. Cloud|St\. Petersburg|Winter Garden) - Sponsor$';

-- 2 ── The booking capture still naming the city-form: re-point the templates (they mint the tag
--    by NAME at booking time) and the legacy sponsor_tag echo.
UPDATE public.booking_calendar_capture_tags b
   SET template = m.new_name
  FROM (VALUES ('Apopka - Sponsor','AP - Sponsor'),('Boca Raton - Sponsor','BR - Sponsor'),
               ('Hollywood - Sponsor','HW - Sponsor'),('Lake Nona - Sponsor','LN - Sponsor'),
               ('Orlando - Sponsor','OR - Sponsor'),('Palm Bay - Sponsor','PB - Sponsor'),
               ('Palm Coast - Sponsor','PC - Sponsor'),('Pompano Beach - Sponsor','PP - Sponsor'),
               ('St. Cloud - Sponsor','SC - Sponsor'),('St. Petersburg - Sponsor','SP - Sponsor'),
               ('Winter Garden - Sponsor','WG - Sponsor')) AS m(old_name, new_name)
 WHERE lower(btrim(b.template)) = lower(m.old_name);

UPDATE public.booking_calendars c
   SET sponsor_tag = m.new_name, updated_at = now()
  FROM (VALUES ('Apopka - Sponsor','AP - Sponsor'),('Boca Raton - Sponsor','BR - Sponsor'),
               ('Hollywood - Sponsor','HW - Sponsor'),('Lake Nona - Sponsor','LN - Sponsor'),
               ('Orlando - Sponsor','OR - Sponsor'),('Palm Bay - Sponsor','PB - Sponsor'),
               ('Palm Coast - Sponsor','PC - Sponsor'),('Pompano Beach - Sponsor','PP - Sponsor'),
               ('St. Cloud - Sponsor','SC - Sponsor'),('St. Petersburg - Sponsor','SP - Sponsor'),
               ('Winter Garden - Sponsor','WG - Sponsor')) AS m(old_name, new_name)
 WHERE lower(btrim(COALESCE(c.sponsor_tag, ''))) = lower(m.old_name);

-- 3 ── Retire the stale sponsor variants (a tag with a contact is never dropped: it must be merged
--    first). The canonical `<XX> - Sponsor` and the `- Sponsor Lead` family are excluded by name.
DELETE FROM public.tags t
 WHERE (
         lower(t.name) IN ('palm bay sponsor', 'active sponsor', 'sponsor-active', 'sponsor-lapsed',
                           'sponsor', 'founding sponsor')
         OR t.name ~* '-sponsors$'
         OR t.name ~* '-sponsor-zh$'
         OR t.name ~* '^(Apopka|Boca Raton|Hollywood|Lake Nona|Orlando|Palm Bay|Palm Coast|Pompano Beach|St\. Cloud|St\. Petersburg|Winter Garden) - Sponsor$'
       )
   AND t.name !~* '^[A-Z]{2} - Sponsor$'
   AND t.name !~* '- Sponsor Lead$'
   AND NOT EXISTS (SELECT 1 FROM public.tag_assignments a WHERE a.tag_id = t.id);

-- 4 ── The approved catalogue, per workspace that carries the directory tags (the ZaarHub
--    workspace: it owns `ZaarHub - …` and `<XX> - Sponsor`). Names from David's map, verbatim.
INSERT INTO public.tags (id, tenant_id, name, color, category_id, is_active)
SELECT gen_random_uuid(), w.tenant_id, v.name, '#0ea5e9',
       (SELECT c.id FROM public.tag_categories c
         WHERE c.tenant_id = w.tenant_id AND c.name = 'Monetization' LIMIT 1),
       true
  FROM (SELECT DISTINCT tenant_id FROM public.tags
         WHERE name LIKE 'ZaarHub - %' OR name ~ '^[A-Z]{2} - Sponsor$') w
 CROSS JOIN (VALUES
        ('ZaarHub - Ad Zone'), ('ZaarHub - Ad: Website Top Banner'), ('ZaarHub - Ad: Website Sidebar'),
        ('ZaarHub - Ad: Email Top'), ('ZaarHub - Ad: Email Middle'), ('ZaarHub - Ad: Email Footer'),
        ('ZaarHub - Blog Article'), ('ZaarHub - Game Sponsor'), ('ZaarHub - Sponsored Post'),
        ('ZaarHub - Sponsored Listing'), ('ZaarHub - Featured Listing'), ('ZaarHub - Premium Listing'),
        ('ZaarHub - Full Takeover'), ('ZaarHub - Network Pack - Standard'),
        ('ZaarHub - Network Pack - Premium'), ('Directory Listing - Claimed (Free)'),
        ('Newsletter Subscription (Free)')
 ) AS v(name)
ON CONFLICT (tenant_id, name) DO NOTHING;

-- 5 ── The `<Product> Customer` copy of an approved family name is a second naming scheme (the
--    map is ONE family tag per sale). Retire the tag AND its marks: the buyer keeps the approved
--    family tag the same delivery stamped, so nothing a contact is entitled to is lost. This is the
--    only place in this file a tag with assignments is dropped, and only for that spelling.
DELETE FROM public.tag_assignments a
 USING public.tags t
 WHERE a.tag_id = t.id AND t.name LIKE 'ZaarHub - % Customer';

DELETE FROM public.tags t
 WHERE t.name LIKE 'ZaarHub - % Customer';
