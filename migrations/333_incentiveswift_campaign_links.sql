-- IncentiveSwift campaigns picked inside a CoreSwift automation (kanban t_e85434ec).
--
-- WHAT THIS ADDS (all additive; safe to re-run):
--   a. `tenant_incentiveswift_settings` — per-workspace settings for the IncentiveSwift automation
--      integration: the default tag a campaign click adds, and the LAST SAVED active-campaign list
--      with the time it was fetched (so an IncentiveSwift outage shows the saved list + its age
--      instead of an empty dropdown).
--   b. `campaign_step_campaign_links` — one picked campaign inside one campaign step. The step body
--      carries `{{incentiveswift_campaign:<this id>}}`; the campaign ID (not a URL) is stored here
--      and the current name + URL are resolved at send time.
--   c. `tracked_links.incentiveswift_campaign_id` — a campaign-sourced link IS a tracked link
--      (tags, automation, clicks are the existing link model); this column is the campaign's own
--      identity so a rename/URL change updates the SAME row instead of creating a second one.
--   d. `email_campaign_steps.link_issue` — the flagged reason a step cannot send (e.g. the campaign
--      has ended), shown on the step so the operator sees why the sequence paused.
--
-- No destructive statement in this file.

CREATE TABLE IF NOT EXISTS public.tenant_incentiveswift_settings (
    tenant_id uuid PRIMARY KEY REFERENCES public.tenants(id) ON DELETE CASCADE,
    default_click_tag_id uuid NULL,
    campaigns_cache jsonb NOT NULL DEFAULT '{}'::jsonb,
    campaigns_cached_at timestamptz NULL,
    last_sync_error text NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE public.tenant_incentiveswift_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.tenant_incentiveswift_settings FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.tenant_incentiveswift_settings;
CREATE POLICY tenant_isolation ON public.tenant_incentiveswift_settings
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.tenant_incentiveswift_settings IS
    'Per-workspace settings for picking IncentiveSwift campaigns in automations (migration 333): the default click tag and the last saved active-campaign list + when it was fetched. RLS tenant_isolation.';

CREATE TABLE IF NOT EXISTS public.campaign_step_campaign_links (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    step_id uuid NOT NULL REFERENCES public.email_campaign_steps(id) ON DELETE CASCADE,
    incentiveswift_campaign_id uuid NOT NULL,
    custom_text text NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS campaign_step_campaign_links_step_idx
    ON public.campaign_step_campaign_links (tenant_id, step_id);

ALTER TABLE public.campaign_step_campaign_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.campaign_step_campaign_links FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.campaign_step_campaign_links;
CREATE POLICY tenant_isolation ON public.campaign_step_campaign_links
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.campaign_step_campaign_links IS
    'One IncentiveSwift campaign picked inside one campaign step (migration 333). The step body holds {{incentiveswift_campaign:<id>}}; the campaign ID is stored here and the name + URL resolve at send time. RLS tenant_isolation.';

ALTER TABLE public.tracked_links
    ADD COLUMN IF NOT EXISTS incentiveswift_campaign_id uuid NULL;

CREATE UNIQUE INDEX IF NOT EXISTS tracked_links_tenant_campaign_uniq
    ON public.tracked_links (tenant_id, incentiveswift_campaign_id)
    WHERE incentiveswift_campaign_id IS NOT NULL;

COMMENT ON COLUMN public.tracked_links.incentiveswift_campaign_id IS
    'Set when this tracked link is an IncentiveSwift campaign (migration 333): the campaign''s own id, so a rename/URL change updates this same row.';

ALTER TABLE public.email_campaign_steps
    ADD COLUMN IF NOT EXISTS link_issue text NULL;

COMMENT ON COLUMN public.email_campaign_steps.link_issue IS
    'Plain-English reason this step cannot send (e.g. an IncentiveSwift campaign has ended); set by the runner when it pauses the enrolment, cleared when the step sends (migration 333).';
