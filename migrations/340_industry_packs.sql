-- 340_industry_packs.sql — INDUSTRY PACKS (kanban t_57952d51).
--
-- WHAT THIS ADDS (all additive; every statement is guarded so a re-run is a no-op):
--   a. `products.price_set` — a service in the catalogue may exist WITHOUT a price. Pack services are
--      names only (never an invented $0 price): price_set = false, and the console shows "No price
--      set". Any ordinary product keeps price_set = true (the column default).
--   b. `industry_pack_loads` — ONE row per (workspace, pack): the pack CODE and VERSION that was
--      loaded and a summary of what it added. The unique index is what makes loading the same pack
--      twice add nothing the second time, and what keeps an account that already loaded a pack on the
--      version it loaded when the pack's definition is updated later.
--   c. `industry_pack_items` — the ledger of records a pack load created (pipeline, stage, tag,
--      service, email, automation), so the screen can show exactly what was added and nothing is ever
--      overwritten or silently re-created.
--
-- No destructive statement in this file.

ALTER TABLE public.products ADD COLUMN IF NOT EXISTS price_set boolean NOT NULL DEFAULT true;

COMMENT ON COLUMN public.products.price_set IS
    'false = a name-only service from an industry pack: no price has been set, and the console shows "No price set" instead of an invented $0 (kanban t_57952d51).';

CREATE TABLE IF NOT EXISTS public.industry_pack_loads (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    pack_code    text NOT NULL,
    pack_name    text NOT NULL,
    pack_version integer NOT NULL,
    source       text NOT NULL DEFAULT 'settings',
    loaded_by    uuid,
    summary      jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at   timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE public.industry_pack_loads ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.industry_pack_loads FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.industry_pack_loads;
CREATE POLICY tenant_isolation ON public.industry_pack_loads
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ONE load per workspace per pack: a second load is a no-op, and a later pack version never rewrites
-- an account that already loaded an earlier one.
CREATE UNIQUE INDEX IF NOT EXISTS uq_industry_pack_loads_tenant_pack
    ON public.industry_pack_loads (tenant_id, pack_code);
CREATE INDEX IF NOT EXISTS idx_industry_pack_loads_tenant
    ON public.industry_pack_loads (tenant_id, created_at DESC);

COMMENT ON TABLE public.industry_pack_loads IS
    'One row per (workspace, industry pack) that was loaded: pack version + summary of what it added (kanban t_57952d51).';

CREATE TABLE IF NOT EXISTS public.industry_pack_items (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    load_id      uuid NOT NULL REFERENCES public.industry_pack_loads(id) ON DELETE CASCADE,
    pack_code    text NOT NULL,
    pack_version integer NOT NULL,
    kind         text NOT NULL CHECK (kind IN ('pipeline', 'stage', 'tag', 'service', 'email', 'automation')),
    entity_id    uuid NOT NULL,
    name         text NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE public.industry_pack_items ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.industry_pack_items FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.industry_pack_items;
CREATE POLICY tenant_isolation ON public.industry_pack_items
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE INDEX IF NOT EXISTS idx_industry_pack_items_load
    ON public.industry_pack_items (tenant_id, load_id);
CREATE INDEX IF NOT EXISTS idx_industry_pack_items_pack
    ON public.industry_pack_items (tenant_id, pack_code);

COMMENT ON TABLE public.industry_pack_items IS
    'The records one industry-pack load created (pipeline, stage, tag, service, email, automation) — the proof of what was added (kanban t_57952d51).';
