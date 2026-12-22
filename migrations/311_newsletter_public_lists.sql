-- 311 — PUBLIC NEWSLETTER SUBSCRIBE LISTS (kanban t_b6748c6a)
--
-- ONE public, anonymous subscribe door per list. Letterman (letterman.ai) is the ZaarHub
-- newsletter line; city readers subscribe there and Letterman's contact-sync can copy the new
-- subscriber out when they do. CoreSwift is the CRM and the single home for contacts, lists and
-- tags, so it needs an address Letterman can post to that turns one subscriber into:
--   contact (upserted inside the tenant)  ->  "<City> - Subscribers" list member
--   ->  "Subscriber" tag  ->  "<code>-zh-newsletter" city tag (the vocabulary the directory's
--   own newsletter sync already uses).
--
-- This table IS the per-list mapping: the ten existing city lists map 1:1 to the ten existing
-- city publications and their existing tags — no new list name, tag name or contact is invented.
-- `token` is the public path segment (a deterministic md5 of tenant + city slug, so a replay of
-- this migration on a fresh install yields the same public addresses).
--
-- Tenant table under the standard tenant_isolation policy; the public door resolves the list
-- from the token and writes in the service scope (the same scope every public door uses).

CREATE TABLE IF NOT EXISTS public.newsletter_public_lists (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    list_id      uuid NOT NULL REFERENCES public.lists(id) ON DELETE CASCADE,
    city         text NOT NULL,
    city_slug    text NOT NULL,
    publication  text NOT NULL,
    domain       text NOT NULL,
    tag_name     text NOT NULL,
    token        text NOT NULL UNIQUE,
    is_active    boolean NOT NULL DEFAULT true,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT newsletter_public_lists_tenant_list_key UNIQUE (tenant_id, list_id),
    CONSTRAINT newsletter_public_lists_tenant_slug_key UNIQUE (tenant_id, city_slug)
);

COMMENT ON TABLE public.newsletter_public_lists IS
    'Per-list public newsletter subscribe mapping (kanban t_b6748c6a): one row = one city publication, its existing "<City> - Subscribers" list, its existing city newsletter tag, and the unguessable public token the hosted subscribe page and JSON door use.';

ALTER TABLE public.newsletter_public_lists ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.newsletter_public_lists FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.newsletter_public_lists;
CREATE POLICY tenant_isolation ON public.newsletter_public_lists
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- Seed the ZaarHub workspace's ten city lists -> ten publications. Everything is looked up by
-- name inside the existing tenant, so a fresh database (no ZaarHub tenant yet) simply inserts
-- nothing and the migration stays replayable. `tags` is joined so the row can only be created
-- where the newsletter tag vocabulary really exists.
WITH city(city, city_slug, publication, domain, tag_name, list_name) AS (
    VALUES
        ('Apopka',         'apopka',         'Rooted in Apopka',       'rootedinapopka.com',        'ap-zh-newsletter', 'Apopka - Subscribers'),
        ('Boca Raton',     'boca-raton',     'Boca Luxe Ledger',       'bocaluxeledger.com',        'br-zh-newsletter', 'Boca Raton - Subscribers'),
        ('Hollywood',      'hollywood',      'Broadwalk Beat',         'broadwalkbeat.com',         'hw-zh-newsletter', 'Hollywood - Subscribers'),
        ('Lake Nona',      'lake-nona',      'Lake Nona Unpacked',     'lakenonaunpacked.com',      'ln-zh-newsletter', 'Lake Nona - Subscribers'),
        ('Palm Bay',       'palm-bay',       'Palm Bay Pulse',         'palmbaypulse.com',          'pb-zh-newsletter', 'Palm Bay - Subscribers'),
        ('Palm Coast',     'palm-coast',     'Palm Coast Insider',     'palmcoastinsider.com',      'pc-zh-newsletter', 'Palm Coast - Subscribers'),
        ('Pompano Beach',  'pompano-beach',  'Pompano''s Heartbeat',   'pompanosheartbeat.com',     'pp-zh-newsletter', 'Pompano Beach - Subscribers'),
        ('St. Cloud',      'st-cloud',       'St. Cloud Pulse',        'stcloudpulse.com',          'sc-zh-newsletter', 'St. Cloud - Subscribers'),
        ('St. Petersburg', 'st-petersburg',  'Bay Breeze Bulletin',    'baybreezebulletin.com',     'sp-zh-newsletter', 'St. Petersburg - Subscribers'),
        ('Winter Garden',  'winter-garden',  'Rooted in Winter Garden','rootedinwintergarden.com',  'wg-zh-newsletter', 'Winter Garden - Subscribers')
)
INSERT INTO public.newsletter_public_lists
    (id, tenant_id, list_id, city, city_slug, publication, domain, tag_name, token)
SELECT gen_random_uuid(),
       t.id,
       l.id,
       c.city,
       c.city_slug,
       c.publication,
       c.domain,
       c.tag_name,
       md5('newsletter:' || t.slug || ':' || c.city_slug)
FROM city c
JOIN public.tenants t ON t.slug = 'zaarhub'
JOIN public.lists l ON l.tenant_id = t.id AND l.name = c.list_name AND l.is_active = true
JOIN public.tags g ON g.tenant_id = t.id AND g.name = c.tag_name
ON CONFLICT (tenant_id, list_id) DO NOTHING;
