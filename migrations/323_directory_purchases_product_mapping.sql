-- 323_directory_purchases_product_mapping.sql — directory purchases land in the purchases ledger
-- via an admin-editable per-workspace SKU→product mapping (David, 2026-12-27, kanban t_c3f1344f).
--
-- WHAT THE BOX HAD (measured before this migration): the purchase webhook
-- (`src/inbound/purchase_sync.rs`) matched a buyer by email and attached the `<Product> Customer`
-- tag, but wrote NO row to the `purchases` ledger. A directory sale (multi-directory / zaarhub)
-- therefore never became "money this contact has spent" — the lifetime-value read stayed silent
-- about it. `purchases.source` accepted manual|booking|deal|subscription|import only, and there
-- was no way to say which directory product (SKU) maps to which CoreSwift product.
--
-- WHAT THIS ADDS (all additive; idempotent; safe to re-run):
--   1. `purchases.source` CHECK widened to also accept 'directory' and 'integration'.
--   2. `purchases.sku` (the seller's product code) and `purchases.source_app` (which app sold it).
--   3. `product_mappings` — the admin-editable, per-workspace map from another app's
--      (source_app, source_sku) to this workspace's own `products` row. Tenant table under the
--      standard tenant_isolation policy (ENABLE + FORCE RLS), same expression as migration 321.
--
-- No destructive statement in this file.

-- 1. Widen the source vocabulary. Drop + re-add the CHECK with the full list.
ALTER TABLE public.purchases DROP CONSTRAINT IF EXISTS purchases_source_check;
ALTER TABLE public.purchases ADD CONSTRAINT purchases_source_check
    CHECK (source IN ('manual', 'booking', 'deal', 'subscription', 'import', 'directory', 'integration'));

-- 2. The seller's product code and the app that sold it.
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS sku text;
ALTER TABLE public.purchases ADD COLUMN IF NOT EXISTS source_app text;

-- 3. The mapping table.
CREATE TABLE IF NOT EXISTS public.product_mappings (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    source_app  text NOT NULL,
    source_sku  text NOT NULL,
    product_id  uuid NOT NULL REFERENCES public.products(id) ON DELETE CASCADE,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

-- One (source_app, source_sku) per workspace, case-insensitive, so an admin cannot map the same
-- seller SKU to two products and the directory webhook's lookup is deterministic.
CREATE UNIQUE INDEX IF NOT EXISTS product_mappings_tenant_app_sku_uniq
    ON public.product_mappings (tenant_id, lower(source_app), lower(source_sku));
CREATE INDEX IF NOT EXISTS product_mappings_tenant_product_idx
    ON public.product_mappings (tenant_id, product_id);

ALTER TABLE public.product_mappings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.product_mappings FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.product_mappings;
CREATE POLICY tenant_isolation ON public.product_mappings
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.product_mappings IS
    'Admin-editable, per-workspace map from another app''s (source_app, source_sku) to this workspace''s own product (migration 323). The directory purchase webhook looks this map up by lower(source_app) + lower(sku-or-product) and writes the mapped product onto the purchases ledger row; an unmapped SKU still records a row with product_id NULL so the admin can map it later and backfill. Tenant table under tenant_isolation.';
