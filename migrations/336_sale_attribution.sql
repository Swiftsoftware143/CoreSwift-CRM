-- 336_sale_attribution.sql — SALE TRACKING BY CAMPAIGN, TRACKED LINK AND AUTOMATION (kanban t_5595cd40).
--
-- WHAT THIS IS.
--   * A "touch" is one person clicking one tracked link. `link_clicks` already records the contact,
--     the time, the link and the message; this file widens it so the SAME row also carries the
--     campaign, automation and step the message belonged to and the UTM values its destination
--     carried. One click = one row = one place to read a touch from (no second click table).
--   * `sale_attributions` saves WHICH touch gets credit for a sale, ONCE, at the moment the deal is
--     won: the LAST real click inside the credit window (default 90 days) before the sale gets full
--     credit; the FIRST touch in that window is saved beside it. No touch in the window -> the
--     contact's UTM campaign, labelled 'utm_only'; neither -> 'unknown'. Nothing is guessed.
--   * Revenue is NOT stored here. It is computed from the money rows at read time (a won deal's own
--     purchase rows, else its value), so a refund lowers the original sale's revenue the next time
--     anybody looks and no stored total can drift.
--
-- All additive and safe to re-run (IF NOT EXISTS / OR REPLACE / guarded policy).

-- ── a. the touch: link_clicks carries the campaign, automation, step and UTM of the click ──────

ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS campaign_id uuid;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS campaign_name text;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS automation_rule_id uuid;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS automation_name text;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS step_index integer;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS step_label text;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS utm_source text;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS utm_medium text;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS utm_campaign text;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS utm_term text;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS utm_content text;

-- The credit lookup reads one contact's real clicks by time; the bot filter is in the predicate.
CREATE INDEX IF NOT EXISTS idx_link_clicks_touch_window
    ON public.link_clicks (tenant_id, contact_id, clicked_at DESC) WHERE is_bot = false;

-- ── b. sale_attributions — one row per won deal: the credit saved when the sale happened ────────

CREATE TABLE IF NOT EXISTS public.sale_attributions (
    id                          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id                   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    opportunity_id              uuid NOT NULL REFERENCES public.opportunities(id) ON DELETE CASCADE,
    contact_id                  uuid,
    occurred_at                 timestamptz NOT NULL,
    currency                    text,
    basis                       text NOT NULL CHECK (basis IN ('touches', 'utm_only', 'unknown')),
    credited_touch_id           uuid REFERENCES public.link_clicks(id) ON DELETE SET NULL,
    credited_link_id            uuid,
    credited_link_label         text,
    credited_campaign_id        uuid,
    credited_campaign_name      text,
    credited_automation_rule_id uuid,
    credited_automation_name    text,
    credited_step_label         text,
    credited_clicked_at         timestamptz,
    first_touch_id              uuid REFERENCES public.link_clicks(id) ON DELETE SET NULL,
    first_touch_clicked_at      timestamptz,
    first_link_id               uuid,
    first_campaign_id           uuid,
    first_automation_rule_id    uuid,
    utm_campaign                text,
    window_days                 integer NOT NULL DEFAULT 90,
    attributed_at               timestamptz NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, opportunity_id)
);

ALTER TABLE public.sale_attributions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.sale_attributions FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.sale_attributions;
CREATE POLICY tenant_isolation ON public.sale_attributions
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE INDEX IF NOT EXISTS idx_sale_attributions_contact
    ON public.sale_attributions (tenant_id, contact_id);
-- The three report views group on the credited campaign / link / automation.
CREATE INDEX IF NOT EXISTS idx_sale_attributions_campaign
    ON public.sale_attributions (tenant_id, credited_campaign_id);
CREATE INDEX IF NOT EXISTS idx_sale_attributions_link
    ON public.sale_attributions (tenant_id, credited_link_id);
CREATE INDEX IF NOT EXISTS idx_sale_attributions_automation
    ON public.sale_attributions (tenant_id, credited_automation_rule_id);
