-- 328_product_mappings_interval.sql — a seller SKU can map to ONE product per billing interval
-- (kanban t_11be8f46).
--
-- MEASURED before this migration (live, 2026-12-27): `product_mappings` was keyed on
-- (tenant, lower(source_app), lower(source_sku)) only, and the purchase webhook looked a mapping up
-- by that key alone. The directory's paid plans are sent as ONE SKU each (the plan slug —
-- `zaarhub-featured`, `zaarhub-premium`) with the interval in the payload's own `interval` field,
-- while this workspace holds FOUR products (Featured Monthly/Yearly, Premium Monthly/Yearly). One
-- mapping row per SKU could therefore only ever name one of the two intervals: a yearly sale would
-- have been linked to the MONTHLY product id (and vice versa) — wrong product on a money row.
--
-- WHAT THIS ADDS (additive; idempotent; safe to re-run):
--   1. `product_mappings.interval` (text, NULL = "answers for any interval"), CHECK-limited to the
--      four product intervals so a typo cannot make a mapping permanently unmatchable.
--   2. The unique key is re-cut to include the interval, and the app-name part is compared with
--      separators stripped (`multi-directory` == `multidirectory` == `Multi_Directory`), so the
--      same seller app cannot be mapped twice under two spellings and the lookup cannot miss a
--      mapping because the wire spelling of the app name differs from the one typed in the console.
--
-- No data is destroyed: the old index is replaced by a STRICTER one (same rows, plus interval), and
-- existing rows keep interval NULL = "any interval", which is exactly how they behaved before.

ALTER TABLE public.product_mappings ADD COLUMN IF NOT EXISTS interval text;

ALTER TABLE public.product_mappings DROP CONSTRAINT IF EXISTS product_mappings_interval_check;
ALTER TABLE public.product_mappings ADD CONSTRAINT product_mappings_interval_check
    CHECK (interval IS NULL OR interval IN ('one_off', 'monthly', 'quarterly', 'yearly'));

DROP INDEX IF EXISTS public.product_mappings_tenant_app_sku_uniq;
CREATE UNIQUE INDEX IF NOT EXISTS product_mappings_tenant_app_sku_interval_uniq
    ON public.product_mappings (
        tenant_id,
        regexp_replace(lower(source_app), '[^a-z0-9]', '', 'g'),
        lower(source_sku),
        coalesce(lower(interval), '')
    );

COMMENT ON COLUMN public.product_mappings.interval IS
    'Billing interval this mapping answers for (migration 328). NULL = any interval. The purchase webhook looks a mapping up on (normalised source_app, source_sku, request interval) and prefers the interval-specific row over the NULL row, so one seller SKU (a plan slug) can map to its Monthly and Yearly products separately.';
