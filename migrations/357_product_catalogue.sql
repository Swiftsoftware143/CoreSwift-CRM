-- 357 — PRODUCT CATALOGUE (kanban t_f7f2e9da, Card 13): the seller-facing product gallery the
-- payment cards hang off.
--
-- WHAT THIS ADDS
--   * `product_groups`      — one group per newsletter / brand / company line per account. Every
--     product belongs to EXACTLY ONE group (`products.group_id` NOT NULL). A product name is unique
--     INSIDE one group, never across groups: "Featured Placement" in Newsletter A and in Newsletter
--     B are two rows with their own prices, files, bumps and links. The existing rows are
--     backfilled into one default group named after the account (never an empty group_id).
--   * `product_prices`      — one or more prices per product: one-time or recurring (week/month/
--     quarter/year), an optional compare-at price, its own SKU and label. The checkout charges the
--     stored price row, never a browser-supplied amount.
--   * `product_variants`    — optional size/seat/tier options, each with its own SKU and optional
--     own price (`amount_cents` NULL = the price's amount).
--   * `product_images`      — cover + gallery images: the stable `/api/public/media/<id>` address of
--     a published media-library asset (the bytes stay in R2, never in Postgres).
--   * `product_views`       — one row per public item-page view, so the item report can say how many
--     people looked.
--   * product columns       — description (rich text HTML), SKU, category, item type (product /
--     service / software / package), visibility (public / private / internal), tax note, the price
--     display choice (amount / from / start_free / quote), the per-item button label, the interest
--     tag applied when viewed, the after-purchase automation name, add-ons, the "suggest next" item,
--     the examples flag, the public page slug, and a per-product affiliate commission override.
--   * `purchases.group_id`  — the purchase AND the revenue row carry the group, so reports read
--     "Newsletter A: $X, Newsletter B: $Y".
--   * `checkout_offers.host_product_id` — a bump/upsell can hang off a PRODUCT (offered with every
--     payment link that sells it) as well as off one link.
--   * `payment_links.price_id` / `variant_id` — the price (and option) a link sells.
--
-- Idempotent: safe on a re-run.

SET app.service = 'on';

-- ── 1. GROUPS ────────────────────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS public.product_groups (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    name        text NOT NULL,
    description text,
    colour      text,
    position    integer NOT NULL DEFAULT 0,
    is_active   boolean NOT NULL DEFAULT true,
    -- The one group a product lands in when the caller names none (named after the account).
    is_default  boolean NOT NULL DEFAULT false,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT product_groups_name_shape CHECK (char_length(btrim(name)) BETWEEN 1 AND 80)
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_product_groups_name
    ON public.product_groups (tenant_id, lower(name));
CREATE UNIQUE INDEX IF NOT EXISTS uq_product_groups_default
    ON public.product_groups (tenant_id) WHERE is_default;
CREATE INDEX IF NOT EXISTS idx_product_groups_tenant
    ON public.product_groups (tenant_id, position, name);

-- ── 2. PRODUCT COLUMNS ───────────────────────────────────────────────────────────────────────

ALTER TABLE public.products ADD COLUMN IF NOT EXISTS description text;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS sku text;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS category text;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS item_type text NOT NULL DEFAULT 'product';
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS visibility text NOT NULL DEFAULT 'private';
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS tax_note text;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS price_display text NOT NULL DEFAULT 'amount';
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS button_label text;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS interest_tag text;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS after_purchase_flow text;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS addons text;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS suggest_next_product_id uuid
    REFERENCES public.products(id) ON DELETE SET NULL;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS is_example boolean NOT NULL DEFAULT false;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS slug text;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS affiliate_commission_bp integer;
ALTER TABLE public.products ADD COLUMN IF NOT EXISTS group_id uuid
    REFERENCES public.product_groups(id) ON DELETE RESTRICT;

DO $$ BEGIN
    ALTER TABLE public.products ADD CONSTRAINT products_item_type_check
        CHECK (item_type IN ('product', 'service', 'software', 'package'));
EXCEPTION WHEN duplicate_object THEN NULL; END $$;
DO $$ BEGIN
    ALTER TABLE public.products ADD CONSTRAINT products_visibility_check
        CHECK (visibility IN ('public', 'private', 'internal'));
EXCEPTION WHEN duplicate_object THEN NULL; END $$;
DO $$ BEGIN
    ALTER TABLE public.products ADD CONSTRAINT products_price_display_check
        CHECK (price_display IN ('amount', 'from', 'start_free', 'quote'));
EXCEPTION WHEN duplicate_object THEN NULL; END $$;
DO $$ BEGIN
    ALTER TABLE public.products ADD CONSTRAINT products_affiliate_commission_bp_check
        CHECK (affiliate_commission_bp IS NULL OR (affiliate_commission_bp >= 1 AND affiliate_commission_bp <= 9000));
EXCEPTION WHEN duplicate_object THEN NULL; END $$;

-- The charge interval vocabulary gains 'weekly' (month/week/year, plus the two already allowed).
ALTER TABLE public.products DROP CONSTRAINT IF EXISTS products_interval_check;
ALTER TABLE public.products ADD CONSTRAINT products_interval_check
    CHECK (interval = ANY (ARRAY['one_off'::text, 'weekly'::text, 'monthly'::text, 'quarterly'::text, 'yearly'::text]));

-- ── 3. BACKFILL: ONE DEFAULT GROUP PER ACCOUNT, EVERY EXISTING PRODUCT ASSIGNED ──────────────

INSERT INTO public.product_groups (tenant_id, name, is_default, position)
SELECT t.id, COALESCE(NULLIF(btrim(t.name), ''), 'General'), true, 0
  FROM public.tenants t
 WHERE EXISTS (SELECT 1 FROM public.products p WHERE p.tenant_id = t.id)
   AND NOT EXISTS (SELECT 1 FROM public.product_groups g WHERE g.tenant_id = t.id AND g.is_default)
ON CONFLICT DO NOTHING;

UPDATE public.products p
   SET group_id = g.id
  FROM public.product_groups g
 WHERE p.group_id IS NULL
   AND g.tenant_id = p.tenant_id
   AND g.is_default;

-- expand-of: the SET NOT NULL below is on the `group_id` column THIS file adds and backfills —
-- every product row is assigned its account's default group above before the constraint lands, so
-- no existing row can fail it. A group is required on purpose (never an empty group_id).
ALTER TABLE public.products ALTER COLUMN group_id SET NOT NULL;

-- Existing rows were an internal seller catalogue, never a public shop.
UPDATE public.products SET visibility = 'internal' WHERE visibility = 'private';

-- A public/private item page slug: readable name + a short piece of the id (unique, unguessable
-- enough for a private link — the id suffix is 8 hex chars from a random UUID).
UPDATE public.products
   SET slug = COALESCE(NULLIF(left(lower(regexp_replace(btrim(name), '[^a-zA-Z0-9]+', '-', 'g')), 60), ''), 'item')
              || '-' || substr(replace(id::text, '-', ''), 1, 8)
 WHERE slug IS NULL;
-- The slug is the PUBLIC item address (`/p/<slug>`), so it is unique across the whole app, not
-- only inside one account (the 8-hex id suffix is what makes a collision practically impossible).
CREATE UNIQUE INDEX IF NOT EXISTS uq_products_slug
    ON public.products (slug) WHERE slug IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_products_group_name
    ON public.products (tenant_id, group_id, lower(name));
CREATE INDEX IF NOT EXISTS idx_products_group
    ON public.products (tenant_id, group_id, is_active, name);
CREATE INDEX IF NOT EXISTS idx_products_suggest_next
    ON public.products (suggest_next_product_id) WHERE suggest_next_product_id IS NOT NULL;

-- ── 4. PRICES ────────────────────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS public.product_prices (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    product_id       uuid NOT NULL REFERENCES public.products(id) ON DELETE CASCADE,
    label            text NOT NULL,
    interval         text NOT NULL DEFAULT 'one_off'
        CHECK (interval IN ('one_off', 'weekly', 'monthly', 'quarterly', 'yearly')),
    amount_cents     bigint NOT NULL CHECK (amount_cents >= 0),
    compare_at_cents bigint CHECK (compare_at_cents IS NULL OR compare_at_cents > 0),
    currency         text NOT NULL DEFAULT 'USD',
    sku              text,
    position         integer NOT NULL DEFAULT 0,
    is_active        boolean NOT NULL DEFAULT true,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT product_prices_label_shape CHECK (char_length(btrim(label)) BETWEEN 1 AND 80)
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_product_prices_sku
    ON public.product_prices (tenant_id, product_id, lower(sku)) WHERE sku IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_product_prices_product
    ON public.product_prices (tenant_id, product_id, position, created_at);
CREATE INDEX IF NOT EXISTS idx_product_prices_fk
    ON public.product_prices (product_id);

-- Every existing product keeps its current price as its first price row.
INSERT INTO public.product_prices (tenant_id, product_id, label, interval, amount_cents, currency, position, is_active)
SELECT p.tenant_id,
       p.id,
       CASE p.interval
           WHEN 'monthly' THEN 'Monthly'
           WHEN 'weekly' THEN 'Weekly'
           WHEN 'quarterly' THEN 'Quarterly'
           WHEN 'yearly' THEN 'Yearly'
           ELSE 'One-time'
       END,
       p.interval,
       p.price_cents,
       p.currency,
       0,
       true
  FROM public.products p
 WHERE NOT EXISTS (SELECT 1 FROM public.product_prices pp WHERE pp.product_id = p.id);

-- ── 5. VARIANTS ──────────────────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS public.product_variants (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    product_id   uuid NOT NULL REFERENCES public.products(id) ON DELETE CASCADE,
    price_id     uuid REFERENCES public.product_prices(id) ON DELETE CASCADE,
    option_name  text NOT NULL,
    label        text NOT NULL,
    sku          text,
    -- NULL = this option is the price's own amount; set = the option's own price.
    amount_cents bigint CHECK (amount_cents IS NULL OR amount_cents >= 0),
    position     integer NOT NULL DEFAULT 0,
    is_active    boolean NOT NULL DEFAULT true,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT product_variants_option_shape CHECK (char_length(btrim(option_name)) BETWEEN 1 AND 60),
    CONSTRAINT product_variants_label_shape CHECK (char_length(btrim(label)) BETWEEN 1 AND 80)
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_product_variants_option_label
    ON public.product_variants (tenant_id, product_id, lower(option_name), lower(label));
CREATE INDEX IF NOT EXISTS idx_product_variants_product
    ON public.product_variants (tenant_id, product_id, position);
CREATE INDEX IF NOT EXISTS idx_product_variants_fk
    ON public.product_variants (product_id);
CREATE INDEX IF NOT EXISTS idx_product_variants_price_fk
    ON public.product_variants (price_id) WHERE price_id IS NOT NULL;

-- ── 6. IMAGES ────────────────────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS public.product_images (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    product_id uuid NOT NULL REFERENCES public.products(id) ON DELETE CASCADE,
    url        text NOT NULL,
    alt        text,
    position   integer NOT NULL DEFAULT 0,
    is_cover   boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT product_images_url_shape CHECK (char_length(url) BETWEEN 1 AND 500)
);
CREATE INDEX IF NOT EXISTS idx_product_images_product
    ON public.product_images (tenant_id, product_id, position);
CREATE INDEX IF NOT EXISTS idx_product_images_fk
    ON public.product_images (product_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_product_images_cover
    ON public.product_images (tenant_id, product_id) WHERE is_cover;

-- ── 7. VIEWS (item report) ───────────────────────────────────────────────────────────────────

CREATE TABLE IF NOT EXISTS public.product_views (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    product_id uuid NOT NULL REFERENCES public.products(id) ON DELETE CASCADE,
    contact_id uuid REFERENCES public.contacts(id) ON DELETE SET NULL,
    source     text NOT NULL DEFAULT 'page',
    viewed_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_product_views_product
    ON public.product_views (tenant_id, product_id, viewed_at DESC);

-- ── 8. RELATIONSHIPS ON THE PRODUCT ──────────────────────────────────────────────────────────

-- A bump/upsell can hang off a PRODUCT (offered on every link that sells it), not only one link.
ALTER TABLE public.checkout_offers ADD COLUMN IF NOT EXISTS host_product_id uuid
    REFERENCES public.products(id) ON DELETE CASCADE;
ALTER TABLE public.checkout_offers ALTER COLUMN payment_link_id DROP NOT NULL;
ALTER TABLE public.checkout_offers DROP CONSTRAINT IF EXISTS checkout_offers_scope_check;
ALTER TABLE public.checkout_offers ADD CONSTRAINT checkout_offers_scope_check
    CHECK (payment_link_id IS NOT NULL OR host_product_id IS NOT NULL);
CREATE INDEX IF NOT EXISTS idx_checkout_offers_host_product
    ON public.checkout_offers (tenant_id, host_product_id, kind) WHERE host_product_id IS NOT NULL;

-- The price (and option) a payment link sells.
ALTER TABLE public.payment_links ADD COLUMN IF NOT EXISTS price_id uuid
    REFERENCES public.product_prices(id) ON DELETE SET NULL;
ALTER TABLE public.payment_links ADD COLUMN IF NOT EXISTS variant_id uuid
    REFERENCES public.product_variants(id) ON DELETE SET NULL;

-- The purchase (the revenue row) carries the group.
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS group_id uuid
    REFERENCES public.product_groups(id) ON DELETE SET NULL;
UPDATE public.purchases pu
   SET group_id = p.group_id
  FROM public.products p
 WHERE pu.group_id IS NULL AND pu.product_id = p.id;
CREATE INDEX IF NOT EXISTS idx_purchases_group
    ON public.purchases (tenant_id, group_id);

ALTER TABLE public.purchases DROP CONSTRAINT IF EXISTS purchases_interval_check;
ALTER TABLE public.purchases ADD CONSTRAINT purchases_interval_check
    CHECK (interval = ANY (ARRAY['one_off'::text, 'weekly'::text, 'monthly'::text, 'quarterly'::text, 'yearly'::text]));

-- ── 9. ROW LEVEL SECURITY — THE SAME POLICY AS EVERY OTHER TENANT TABLE ──────────────────────

ALTER TABLE public.product_groups ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.product_groups FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.product_groups;
CREATE POLICY tenant_isolation ON public.product_groups
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.product_prices ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.product_prices FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.product_prices;
CREATE POLICY tenant_isolation ON public.product_prices
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.product_variants ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.product_variants FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.product_variants;
CREATE POLICY tenant_isolation ON public.product_variants
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.product_images ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.product_images FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.product_images;
CREATE POLICY tenant_isolation ON public.product_images
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.product_views ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.product_views FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.product_views;
CREATE POLICY tenant_isolation ON public.product_views
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.product_groups IS
    'One group per newsletter / brand / company line per account. Every product belongs to exactly one group; product names are unique inside a group, not across groups. Migration 357 (kanban t_f7f2e9da, Card 13).';
COMMENT ON TABLE public.product_prices IS
    'One or more prices per product: one-time or recurring (week/month/quarter/year), optional compare-at price, SKU. The checkout charges the stored row, never a browser-supplied amount. Migration 357.';
COMMENT ON TABLE public.product_variants IS
    'Optional size/seat/tier options of a product, each with its own SKU and optional own price (amount_cents NULL = the price amount). Migration 357.';
COMMENT ON TABLE public.product_images IS
    'Cover + gallery images of a product: the stable /api/public/media/<id> address of a published media-library asset. Migration 357.';
COMMENT ON TABLE public.product_views IS
    'Every public item-page view of a product, so the item report can count how many people looked. Migration 357.';
