-- 332_link_categories_per_tenant_system_tags.sql — link types become PER-TENANT, and their default
-- tags become visible SYSTEM TAGS.
--
-- WHAT THE BOX HAD (measured before this migration): `link_categories` (migrations 321 + 322) is a
-- GLOBAL table — one row per slug, shared by every workspace. A workspace that switched a type off,
-- renamed its default click tag, or added its own custom type changed that row for every OTHER
-- workspace too. The default click/completion tags it names were plain tags: nothing on `tags`
-- told an operator (or this app) that a given tag is a product default rather than something they
-- typed themselves.
--
-- WHAT THIS ADDS (all additive; safe to re-run):
--   a. `tags.is_system` — a tag minted from the link-type catalogue (or any other product default)
--      carries `is_system = true`; a tag an operator typed themselves is `false`.
--   b. `tenant_link_categories` — the TENANT's own copy of the catalogue: one row per
--      (tenant, slug), editable without touching any other workspace. RLS'd like every other tenant
--      table (`tenant_sms_settings`, migration 297).
--   c. `link_categories` (the GLOBAL template) is updated to the owner's slug-style tag vocabulary
--      (`clicked-survey`, `takes-surveys`, ...) — this is the ONE source new workspaces and the
--      worker sweep read from; it is never written to by a tenant's own edits.
--   d. Every existing tenant gets its own `tenant_link_categories` rows, copied from the template.
--   e. Every existing tenant gets the concrete system tags the template names (click + completion),
--      upserted with `is_system = true` so a tag that already existed under that name is marked
--      system without disturbing its id or its assignments.
--
-- Live today: 11 tenants, 705 tags, 0 tracked links / 0 clicks — so (d) and (e) have nothing to
-- remap, only to seed. No destructive statement in this file.

-- a. tags.is_system ---------------------------------------------------------------------------

ALTER TABLE public.tags ADD COLUMN IF NOT EXISTS is_system boolean NOT NULL DEFAULT false;

-- b. tenant_link_categories ---------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.tenant_link_categories (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    slug text NOT NULL,
    label text NOT NULL,
    click_tag_name text,
    completion_tag_name text,
    completion_after_clicks integer NOT NULL DEFAULT 0,
    is_enabled boolean NOT NULL DEFAULT true,
    is_system boolean NOT NULL DEFAULT true,
    sort_order integer NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, slug)
);

ALTER TABLE public.tenant_link_categories ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.tenant_link_categories FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.tenant_link_categories;
CREATE POLICY tenant_isolation ON public.tenant_link_categories
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.tenant_link_categories IS
    'Per-workspace copy of the link-type catalogue (migration 332). One row per (tenant, slug); a '
    'workspace switching a type on/off or renaming its default tag changes only its own row. Seeded '
    'from the global template (public.link_categories) at signup and by the worker sweep '
    '(tracked_links::system_tags); a tenant''s own edits are never overwritten by a later seed. '
    'ENABLE + FORCE row-level security with the standard tenant_isolation policy.';

-- c. the global template's vocabulary -------------------------------------------------------------

UPDATE public.link_categories AS lc
   SET label = v.label,
       click_tag_name = v.click_tag_name,
       completion_tag_name = v.completion_tag_name,
       completion_after_clicks = v.completion_after_clicks,
       is_enabled = v.is_enabled,
       sort_order = v.sort_order
  FROM (VALUES
    ('survey',     'Survey',                'clicked-survey',     'takes-surveys', 3, true,  10),
    ('offer',      'Offer or discount',      'clicked-offer',      NULL,            0, true,  20),
    ('booking',    'Booking',                'clicked-booking',    NULL,            0, true,  30),
    ('content',    'Blog or article',        'reads-content',      NULL,            0, true,  40),
    ('download',   'Download or lead magnet','clicked-download',   NULL,            0, true,  50),
    ('outgoing',   'Outgoing link',          'clicks-outgoing',    NULL,            0, true,  60),
    ('preference', 'Preference choice',      NULL,                 NULL,            0, true,  70),
    ('custom',     'Custom',                 NULL,                 NULL,            0, true,  80),
    ('quiz',       'Quiz',                   'clicked-quiz',       NULL,            0, false, 110),
    ('poll',       'Poll or vote',           'clicked-poll',       NULL,            0, false, 120),
    ('contest',    'Contest or giveaway',    'clicked-giveaway',   NULL,            0, false, 130),
    ('review',     'Review request',        'clicked-review',     NULL,            0, false, 140),
    ('referral',   'Referral',               'clicked-referral',  NULL,            0, false, 150),
    ('article',    'Blog or article',        'reads-content',      NULL,            0, false, 160),
    ('video',      'Video',                  'watches-video',      NULL,            0, false, 170),
    ('podcast',    'Podcast or audio',       'listens-audio',      NULL,            0, false, 180),
    ('newsletter', 'Newsletter signup',      'clicked-newsletter', NULL,            0, false, 190),
    ('social',     'Social profile',         'clicked-social',     NULL,            0, false, 200),
    ('product',    'Product page',           'viewed-product',     NULL,            0, false, 210),
    ('pricing',    'Pricing or upgrade',     'clicked-pricing',    NULL,            0, false, 220),
    ('checkout',   'Checkout',               'clicked-checkout',   NULL,            0, false, 230),
    ('trial',      'Free trial or signup',   'clicked-trial',      NULL,            0, false, 240),
    ('quote',      'Quote or proposal',      'clicked-quote',      NULL,            0, false, 250),
    ('invoice',    'Invoice or payment',     'clicked-payment',    NULL,            0, false, 260),
    ('event',      'Event or webinar',       'clicked-event',      NULL,            0, false, 270),
    ('call',       'Click to call or text',  'clicked-call',       NULL,            0, false, 280),
    ('directions', 'Directions or map',      'clicked-directions', NULL,            0, false, 290),
    ('support',    'Support or help',        'clicked-support',    NULL,            0, false, 300),
    ('affiliate',  'Affiliate link',         'clicked-affiliate',  NULL,            0, false, 310),
    ('sponsor',    'Sponsor or ad',          'clicked-sponsor',    NULL,            0, false, 320),
    ('listing',    'Directory listing',      'clicked-listing',    NULL,            0, false, 330),
    ('reward',     'Incentive or reward',    'clicked-reward',     NULL,            0, false, 340)
  ) AS v(slug, label, click_tag_name, completion_tag_name, completion_after_clicks, is_enabled, sort_order)
 WHERE lc.slug = v.slug;

COMMENT ON TABLE public.link_categories IS
    'Global TEMPLATE for the link-type catalogue (migrations 321 + 322 + 332). Every workspace reads '
    'its own copy from tenant_link_categories (migration 332), seeded from this table; editing a row '
    'here only changes the default a brand-new workspace or sweep seeds, never an existing tenant''s '
    'row. The eight launch types are is_enabled = true (Survey, Offer or discount, Booking, Blog or '
    'article, Download or lead magnet, Outgoing link, Preference choice, Custom); the remaining 24 '
    'ship is_enabled = false and are switched on from a tenant''s own Tracked Links screen.';

-- d. backfill tenant_link_categories for every existing tenant -------------------------------------

INSERT INTO public.tenant_link_categories
    (id, tenant_id, slug, label, click_tag_name, completion_tag_name, completion_after_clicks,
     is_enabled, is_system, sort_order)
SELECT gen_random_uuid(), t.id, lc.slug, lc.label, lc.click_tag_name, lc.completion_tag_name,
       lc.completion_after_clicks, lc.is_enabled, true, lc.sort_order
  FROM public.tenants t
 CROSS JOIN public.link_categories lc
ON CONFLICT (tenant_id, slug) DO NOTHING;

-- e. backfill the concrete system tags for every existing tenant -----------------------------------

WITH template_tag_names AS (
    SELECT DISTINCT click_tag_name AS name
      FROM public.link_categories
     WHERE click_tag_name IS NOT NULL AND btrim(click_tag_name) <> '' AND click_tag_name NOT LIKE '%[%'
    UNION
    SELECT DISTINCT completion_tag_name AS name
      FROM public.link_categories
     WHERE completion_tag_name IS NOT NULL AND btrim(completion_tag_name) <> '' AND completion_tag_name NOT LIKE '%[%'
)
INSERT INTO public.tags (id, tenant_id, name, is_system)
SELECT gen_random_uuid(), t.id, tt.name, true
  FROM public.tenants t
 CROSS JOIN template_tag_names tt
ON CONFLICT (tenant_id, name) DO UPDATE SET is_system = true;
