-- 322_link_category_expansion.sql — the rest of the link-type catalogue, switchable in settings
-- (David Dec 26 link-tagging spec, kanban t_e9ff3e4f).
--
-- WHAT THE BOX HAD (measured before this migration): link_categories carried only the eight launch
-- types (survey, offer, booking, content, download, outgoing, preference, custom). The spec names a
-- full catalogue across six families — Engagement (quiz, poll, contest/giveaway, review, referral),
-- Content (article, video, podcast, newsletter signup, social), Sales (product, pricing, checkout,
-- trial, quote, invoice), Appointments/contact (event/webinar, call/text, directions, support),
-- Partners/media (affiliate, sponsor, directory listing, reward) — and says the launch dropdown is
-- the eight, with the REST switchable in settings.
--
-- WHAT THIS ADDS (all additive; safe to re-run):
--   24 catalogue rows, is_enabled = false so the picker (which reads is_enabled = true) still shows
--   exactly the launch eight. Each row carries its own default CLICK tag name; none of the added
--   types claims a completion tag (completion is the Survey behaviour: submission or N clicks).
--   A row is switched on/off from the Tracked Links screen (Link types card) through
--   PATCH /api/tracked-links/catalog/:slug; switching one on puts it in the dropdown and creating a
--   link of that type ensures its workspace tag on demand.
--
-- link_categories is a GLOBAL catalogue (no tenant_id, no RLS) — the product's vocabulary, not
-- tenant data. No destructive statement in this file.

INSERT INTO public.link_categories
    (slug, label, click_tag_name, completion_tag_name, completion_after_clicks, is_enabled, sort_order)
VALUES
    -- Engagement
    ('quiz',       'Quiz',               'Clicked Quiz',      NULL, 0, false, 110),
    ('poll',       'Poll',               'Clicked Poll',      NULL, 0, false, 120),
    ('contest',    'Contest / giveaway', 'Clicked Giveaway',  NULL, 0, false, 130),
    ('review',     'Review',             'Clicked Review',    NULL, 0, false, 140),
    ('referral',   'Referral',           'Clicked Referral',  NULL, 0, false, 150),
    -- Content
    ('article',    'Blog / article',     'Reads Content',     NULL, 0, false, 160),
    ('video',      'Video',              'Watches Video',     NULL, 0, false, 170),
    ('podcast',    'Podcast',            'Listens to Audio',  NULL, 0, false, 180),
    ('newsletter', 'Newsletter signup',  'Clicked Newsletter',NULL, 0, false, 190),
    ('social',     'Social',             'Clicked Social',    NULL, 0, false, 200),
    -- Sales
    ('product',    'Product',            'Viewed Product',    NULL, 0, false, 210),
    ('pricing',    'Pricing',            'Clicked Pricing',   NULL, 0, false, 220),
    ('checkout',   'Checkout',           'Clicked Checkout',  NULL, 0, false, 230),
    ('trial',      'Trial',              'Clicked Trial',     NULL, 0, false, 240),
    ('quote',      'Quote',              'Clicked Quote',     NULL, 0, false, 250),
    ('invoice',    'Invoice',            'Clicked Payment',   NULL, 0, false, 260),
    -- Appointments / contact
    ('event',      'Event / webinar',    'Clicked Event',     NULL, 0, false, 270),
    ('call',       'Call / text',        'Clicked Call',      NULL, 0, false, 280),
    ('directions', 'Directions',         'Clicked Directions',NULL, 0, false, 290),
    ('support',    'Support',            'Clicked Support',   NULL, 0, false, 300),
    -- Partners / media
    ('affiliate',  'Affiliate',          'Clicked Affiliate', NULL, 0, false, 310),
    ('sponsor',    'Sponsor',            'Clicked Sponsor',   NULL, 0, false, 320),
    ('listing',    'Directory listing',  'Clicked Listing',   NULL, 0, false, 330),
    ('reward',     'Reward',             'Clicked Reward',    NULL, 0, false, 340)
ON CONFLICT (slug) DO NOTHING;

COMMENT ON TABLE public.link_categories IS
    'Global catalogue of link types for tracked links (migrations 321 + 322). The eight published launch types are is_enabled = true (Survey, Offer, Booking, Content, Download, Outgoing, Preference choice, Custom); the remaining 24 types ship is_enabled = false and are switched on or off from the Tracked Links screen (PATCH /api/tracked-links/catalog/:slug). click_tag_name / completion_tag_name are per-workspace tags ensured on demand.';
