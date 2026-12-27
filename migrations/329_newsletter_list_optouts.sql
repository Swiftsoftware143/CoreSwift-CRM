-- 329 — NEWSLETTER OPT-OUT IS PER LIST, NOT GLOBAL (kanban t_a332b4b2)
--
-- MEASURED before this migration (live, 2026-12-27, ZaarHub workspace): the newsletter unsubscribe
-- door (src/newsletter_public.rs) deleted the person from THIS city's list and then wrote a
-- TENANT-WIDE `email_suppressions` row (mail_class='bulk', source='newsletter_public_page'). From
-- that moment every subscribe door answered 409 "suppressed" for that address — including the
-- subscribe door of a DIFFERENT city's newsletter — so a reader who moved from St. Petersburg to
-- Palm Bay could never join the new city's list, and only an owner could lift the row.
--
-- A newsletter is a per-city LIST: leaving one city's newsletter is not "stop all email". This
-- table records that choice against the ONE list it was made on (`list_id`), the same shape
-- `email_campaign_optouts` (migration 183) already uses for a per-campaign opt-out.
--
--   * read by the public subscribe door (a per-list opt-out does NOT refuse a subscription — the
--     person may join the new city, or re-join this one: the row is cleared on subscribe);
--   * read by the broadcast audience resolver so the list's own sends skip the address;
--   * the GLOBAL opt-out stays where it was: an `email_suppressions` row for the explicit
--     "unsubscribe from ALL emails" choice on the page (mail_class='all').
--
-- Additive; idempotent; safe to re-run. Tenant table under the standard tenant_isolation policy.

CREATE TABLE IF NOT EXISTS public.newsletter_list_opt_outs (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    list_id     uuid NOT NULL REFERENCES public.lists(id) ON DELETE CASCADE,
    address     text NOT NULL,
    reason      text NOT NULL DEFAULT 'unsubscribed',
    source      text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT newsletter_list_opt_outs_reason_check
        CHECK (reason = ANY (ARRAY['unsubscribed'::text, 'manual'::text])),
    CONSTRAINT newsletter_list_opt_outs_tenant_list_address_key
        UNIQUE (tenant_id, list_id, address)
);

CREATE INDEX IF NOT EXISTS idx_newsletter_list_opt_outs_lookup
    ON public.newsletter_list_opt_outs (tenant_id, address);

COMMENT ON TABLE public.newsletter_list_opt_outs IS
    'Per-list newsletter opt-out (kanban t_a332b4b2): one row = this address left THIS list (one city newsletter). Does not block any other list, and the public subscribe door clears it when the person subscribes again. Global stop-all stays in email_suppressions.';

ALTER TABLE public.newsletter_list_opt_outs ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.newsletter_list_opt_outs FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.newsletter_list_opt_outs;
CREATE POLICY tenant_isolation ON public.newsletter_list_opt_outs
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
