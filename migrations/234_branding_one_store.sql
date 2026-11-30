-- ONE BRANDING STORE (David, 2026-11-30): "everywhere that the tenant needs to put their branding
-- should all be on one page so they don't have to go all over the software figuring out what to do."
--
-- Measured before this file: a workspace's brand lived in SIX places and different surfaces read
-- different ones —
--   tenants.branding_name / logo_url / accent_color      (the logical place, read by nothing)
--   tenants.settings -> 'email_branding' {brand_name, brand_color, logo_url}   (what the mailer,
--       the support portal, the booking page and the client portal actually read)
--   tenant_logos                                         (the logo BYTES, keyed by tenant — stays)
--   business_profiles.logo_url                           (a second logo field, no writer)
--   helpdesk_sites.name / from_name / brand->>'name'     (a third name and a from-name, no writer)
--   tenant_email_signatures                              (the signature block — its own table, and it
--       stays: one store, edited on the branding page)
--
-- THE DECISION — the tenants COLUMNS win, and the reason is blast radius: `tenants` is the row every
-- consumer already joins (the mailer loads it, the booking page loads it, the portal host resolves to
-- it), it is already backed up and exported, and each field is a typed column a constraint can hold
-- (accent_color is varchar(7), so an 8-digit or free-text colour cannot be stored at all).
--
-- WHAT IS MIGRATED INTO IT — the settings document, the helpdesk site, and the business profile —
-- then the duplicate key is DELETED so no second writable copy exists: `settings -> 'email_branding'`
-- is removed from every row. Any reader that was missed now reads nothing and shows the un-branded
-- fallback, which is visible; a copy left behind would be invisible drift.
--
-- Idempotent: every statement is guarded, so replaying this file changes nothing.

-- ── 1. The two fields the columns were missing ────────────────────────────────────────────────
-- support/portal name: what the desk answers as ("SwiftSoftware Support"). email from NAME: the
-- friendly name on outbound mail (the address stays the platform's verified sender).
ALTER TABLE tenants ADD COLUMN IF NOT EXISTS brand_support_name text;
ALTER TABLE tenants ADD COLUMN IF NOT EXISTS brand_email_from  text;

-- ── 2. Backfill the canonical columns from the copies (canonical value wins where both exist) ──
UPDATE tenants t
   SET branding_name = COALESCE(
         NULLIF(btrim(t.branding_name), ''),
         NULLIF(btrim(t.settings -> 'email_branding' ->> 'brand_name'), ''))
 WHERE t.branding_name IS NULL OR btrim(t.branding_name) = '';

UPDATE tenants t
   SET logo_url = COALESCE(
         NULLIF(btrim(t.logo_url), ''),
         NULLIF(btrim(t.settings -> 'email_branding' ->> 'logo_url'), ''),
         NULLIF(btrim(bp.logo_url), ''))
  FROM (SELECT DISTINCT ON (tenant_id) tenant_id, logo_url
          FROM business_profiles
         WHERE tenant_id IS NOT NULL AND NULLIF(btrim(logo_url), '') IS NOT NULL
         ORDER BY tenant_id, created_at DESC) bp
 WHERE bp.tenant_id = t.id
   AND (t.logo_url IS NULL OR btrim(t.logo_url) = '');

-- A business profile with no tenant join (a lead, not a workspace) has no row here to write to;
-- its logo stays where it is and NOTHING reads it as workspace branding. Recorded as a NOTICE so the
-- residue is visible instead of silent.
DO $$
DECLARE orphan int;
BEGIN
    SELECT count(*) INTO orphan FROM business_profiles
     WHERE NULLIF(btrim(logo_url), '') IS NOT NULL AND tenant_id IS NULL;
    IF orphan > 0 THEN
        RAISE NOTICE 'branding migration: % business_profile logo(s) have no tenant and were left alone', orphan;
    END IF;
END $$;

-- The colour. `accent_color` is varchar(7) so it can only hold #rrggbb; a stored brand_color that is
-- not exactly that shape is ignored (the renderer re-checks anyway).
UPDATE tenants t
   SET accent_color = lower(t.settings -> 'email_branding' ->> 'brand_color')
 WHERE lower(t.settings -> 'email_branding' ->> 'brand_color') ~ '^#[0-9a-f]{6}$'
   AND (t.accent_color IS NULL OR lower(t.accent_color) IS DISTINCT FROM lower(t.settings -> 'email_branding' ->> 'brand_color'));

-- The untouched DB defaults are not colours anybody chose. Measured 2026-11-30: all 8 live tenants
-- carried accent_color '#10B981' and primary_color '#3B82F6' and none had ever opened a colour
-- picker. Left in place, the first reader of the canonical colour would repaint every portal green.
-- So a default that was never overridden becomes NULL = "not chosen", and the renderer's own default
-- (#4f46e5, what every page shows today) applies — no visible change for anyone.
UPDATE tenants
   SET accent_color = NULL
 WHERE accent_color = '#10B981'
   AND (settings -> 'email_branding' ->> 'brand_color') IS NULL;
UPDATE tenants
   SET primary_color = NULL
 WHERE primary_color = '#3B82F6'
   AND (settings -> 'email_branding' ->> 'brand_color') IS NULL;

-- Support name / email from-name: the helpdesk site is the only place either ever existed.
UPDATE tenants t
   SET brand_support_name = NULLIF(btrim(COALESCE(NULLIF(hs.brand ->> 'name', ''), hs.name)), '')
  FROM helpdesk_sites hs
 WHERE hs.tenant_id = t.id
   AND t.brand_support_name IS NULL
   AND NULLIF(btrim(COALESCE(NULLIF(hs.brand ->> 'name', ''), hs.name)), '') IS NOT NULL;

UPDATE tenants t
   SET brand_email_from = NULLIF(btrim(hs.from_name), '')
  FROM helpdesk_sites hs
 WHERE hs.tenant_id = t.id
   AND t.brand_email_from IS NULL
   AND NULLIF(btrim(hs.from_name), '') IS NOT NULL;

-- ── 3. Delete the second writable copy ────────────────────────────────────────────────────────
-- The document is gone from every row. `settings` stays an object (other keys live in it).
UPDATE tenants
   SET settings = settings - 'email_branding'
 WHERE settings ? 'email_branding';

-- ── 4. Prove it, from the data ────────────────────────────────────────────────────────────────
DO $$
DECLARE
    leftovers int;
    coloured  int;
BEGIN
    SELECT count(*) INTO leftovers FROM tenants WHERE settings ? 'email_branding';
    IF leftovers > 0 THEN
        RAISE EXCEPTION 'branding migration: % row(s) still carry settings->email_branding', leftovers;
    END IF;
    SELECT count(*) INTO coloured FROM tenants WHERE accent_color IS NOT NULL;
    RAISE NOTICE 'branding: one store (tenants columns); % workspace(s) carry a chosen colour', coloured;
END $$;
