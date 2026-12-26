-- 321_link_tagging_engine.sql — the link-tagging engine (David Dec 26 spec, kanban t_30de16b1).
--
-- WHAT THE BOX HAD (measured before this migration): tracked_links / link_clicks existed with 0
-- rows; a link could carry tags from a 4-item kind list (interest/visited/offer/custom), a click
-- applied them INLINE in the redirect transaction, and the only trigger a click could feed was
-- TagAdded. There was no per-recipient token ledger, no LinkClicked trigger, no start/stop
-- automation action, no bot/scanner filter, no completion signal, no re-entry ledger and no
-- category/default-tag catalogue.
--
-- WHAT THIS ADDS (all additive; safe to re-run):
--   1. link_categories — the GLOBAL catalogue of link types. The launch set is the eight the
--      spec names: Survey, Offer, Booking, Content, Download, Outgoing, Preference choice, Custom.
--      Each carries its default CLICK tag name and (for Survey) a COMPLETION tag name applied only
--      on a completion signal (or after N survey-link clicks). `is_enabled` lets the launch set be
--      switched later without a code change.
--   2. tracked_links.category (slug of the catalogue row), .automation_rule_id (automation to
--      start when this link is clicked, optional), .completion_tag_id / .completion_after_clicks
--      (clicked vs completed), .bot_filter (default on).
--   3. link_tokens — one row per (link, contact, outbound message): the token minted by send-time
--      rendering is a signed snapshot; this table is the ledger that says WHICH contact/message
--      it was minted for, and links link_clicks back to the token. No raw contact id is ever put
--      in a URL.
--   4. link_clicks.token_id / is_bot / filtered_reason / completed_at / completion_source —
--      scanner clicks are logged and flagged, never tag a contact or start an automation; a
--      completion signal marks the click completed instead of counting as another click.
--   5. automation_entries — the re-entry ledger: an automation is entered ONCE per contact unless
--      the rule opts in to re-entry (trigger_config.allow_reentry = true). This is what makes a
--      click -> automation -> tag -> automation cycle terminate, and StopAutomation closes it.
--
-- TENANT ISOLATION: link_tokens and automation_entries are tenant tables under the standard
-- tenant_isolation policy (ENABLE + FORCE RLS). link_categories has no tenant_id (global catalogue).
-- No destructive statement in this file.

CREATE TABLE IF NOT EXISTS public.link_categories (
    slug                   text PRIMARY KEY,
    label                  text NOT NULL,
    click_tag_name         text,
    completion_tag_name    text,
    completion_after_clicks integer NOT NULL DEFAULT 0,
    is_enabled             boolean NOT NULL DEFAULT true,
    sort_order             integer NOT NULL DEFAULT 0,
    created_at             timestamptz NOT NULL DEFAULT now()
);

INSERT INTO public.link_categories
    (slug, label, click_tag_name, completion_tag_name, completion_after_clicks, is_enabled, sort_order)
VALUES
    ('survey',     'Survey',           'Clicked Survey',    'Completed Survey', 3, true, 10),
    ('offer',      'Offer',            'Clicked Offer',     NULL,               0, true, 20),
    ('booking',    'Booking',          'Clicked Booking',   NULL,               0, true, 30),
    ('content',    'Content',          'Clicked Content',   NULL,               0, true, 40),
    ('download',   'Download',         'Downloaded',        NULL,               0, true, 50),
    ('outgoing',   'Outgoing',         'Outgoing Link',     NULL,               0, true, 60),
    ('preference', 'Preference choice','Preference Choice', NULL,               0, true, 70),
    ('custom',     'Custom',           NULL,                NULL,               0, true, 80)
ON CONFLICT (slug) DO NOTHING;

COMMENT ON TABLE public.link_categories IS
    'Global catalogue of link types for tracked links (migration 321). The launch set is the eight published categories; is_enabled lets a later launch switch a category off without code. click_tag_name / completion_tag_name are per-workspace tags ensured on demand.';

ALTER TABLE public.tracked_links ADD COLUMN IF NOT EXISTS category text NOT NULL DEFAULT 'custom';
ALTER TABLE public.tracked_links ADD COLUMN IF NOT EXISTS automation_rule_id uuid
    REFERENCES public.automation_rules(id) ON DELETE SET NULL;
ALTER TABLE public.tracked_links ADD COLUMN IF NOT EXISTS completion_tag_id uuid
    REFERENCES public.tags(id) ON DELETE SET NULL;
ALTER TABLE public.tracked_links ADD COLUMN IF NOT EXISTS completion_after_clicks integer NOT NULL DEFAULT 0;
ALTER TABLE public.tracked_links ADD COLUMN IF NOT EXISTS bot_filter boolean NOT NULL DEFAULT true;

CREATE INDEX IF NOT EXISTS idx_tracked_links_tenant_category
    ON public.tracked_links (tenant_id, category);

CREATE TABLE IF NOT EXISTS public.link_tokens (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id           uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    tracked_link_id     uuid NOT NULL REFERENCES public.tracked_links(id) ON DELETE CASCADE,
    contact_id          uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    outbound_message_id uuid REFERENCES public.outbound_messages(id) ON DELETE SET NULL,
    created_at          timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_link_tokens_tenant_link
    ON public.link_tokens (tenant_id, tracked_link_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_link_tokens_tenant_contact
    ON public.link_tokens (tenant_id, contact_id);

ALTER TABLE public.link_tokens ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.link_tokens FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.link_tokens;
CREATE POLICY tenant_isolation ON public.link_tokens
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.link_tokens IS
    'One row per (tracked link, contact, outbound message) minted by send-time rendering (migration 321). The redirect URL carries a signed snapshot of the payload; this row is the ledger behind it so a click can be tied to the exact message and token. Tenant table under tenant_isolation.';

ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS token_id uuid
    REFERENCES public.link_tokens(id) ON DELETE SET NULL;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS is_bot boolean NOT NULL DEFAULT false;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS filtered_reason text;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS completed_at timestamptz;
ALTER TABLE public.link_clicks ADD COLUMN IF NOT EXISTS completion_source text;

CREATE INDEX IF NOT EXISTS idx_link_clicks_token ON public.link_clicks (token_id);

CREATE TABLE IF NOT EXISTS public.automation_entries (
    id                     uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id              uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    rule_id                uuid NOT NULL REFERENCES public.automation_rules(id) ON DELETE CASCADE,
    contact_id             uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    entered_via            text NOT NULL DEFAULT 'trigger',
    source_tracked_link_id uuid REFERENCES public.tracked_links(id) ON DELETE SET NULL,
    entered_at             timestamptz NOT NULL DEFAULT now(),
    exited_at              timestamptz
);

CREATE UNIQUE INDEX IF NOT EXISTS automation_entries_rule_contact_uidx
    ON public.automation_entries (rule_id, contact_id);
CREATE INDEX IF NOT EXISTS idx_automation_entries_tenant_contact
    ON public.automation_entries (tenant_id, contact_id, entered_at DESC);

ALTER TABLE public.automation_entries ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.automation_entries FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.automation_entries;
CREATE POLICY tenant_isolation ON public.automation_entries
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.automation_entries IS
    'Re-entry ledger: an automation rule is entered once per contact (unique rule_id+contact_id) unless the rule allows re-entry. StartAutomation writes here; StopAutomation sets exited_at and cancels pending steps. Tenant table under tenant_isolation.';
