-- 372_analytics_daily_summary.sql — CARD 20: the analytics home's nightly summary.
--
-- One row per account, per day, per metric — in the ACCOUNT's own time zone. Every tile count the
-- analytics home shows for a PAST day comes from here; today is added live on top. The rollup is a
-- plain INSERT ... ON CONFLICT over the base tables: it never starts an automation, never sends a
-- message and never touches a customer record. Reading a range that has not been rolled up yet
-- fills it once for those days and reuses it from then on.
--
-- Additive and idempotent.
CREATE TABLE IF NOT EXISTS public.analytics_daily_summary (
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    day         date NOT NULL,
    metric      text NOT NULL,
    value       bigint NOT NULL DEFAULT 0,
    computed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, day, metric)
);

CREATE INDEX IF NOT EXISTS analytics_daily_summary_lookup_idx
    ON public.analytics_daily_summary (tenant_id, metric, day);

ALTER TABLE public.analytics_daily_summary ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.analytics_daily_summary FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.analytics_daily_summary;
CREATE POLICY tenant_isolation ON public.analytics_daily_summary
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');
