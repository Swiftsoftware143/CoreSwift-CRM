-- 346: Quotes (kanban t_6adfc57b, Card 4)
--
-- The quote book:
--   * quotes        — one row per VERSION of a quote. A root id groups the versions of one quote;
--                     the version that was sent is immutable (a "sent quote is LOCKED"), an edit
--                     clones it into version+1 as a draft and the old customer link (public_code,
--                     shared by every version) keeps answering with the newest sent version.
--                     Money is stored in whole cents and every total is calculated by the server.
--   * quote_items   — the line items of one quote version: name, description, product reference,
--                     quantity (×1000, so a fraction of an hour is exact), unit price in cents,
--                     line total in cents.
--   * quote_events  — what happened to a quote: created, version, sent, viewed, accepted, declined,
--                     expired, question (from the customer page), not_accepted (a "not accepted
--                     after N days" automation fired). The unique index makes each of those happen
--                     ONCE per quote version (per rule for not_accepted), so an event received
--                     twice never sends, counts or starts an automation twice.
--
-- Also: the existing "Quote follow-up" automation type now starts on "QuoteNotAccepted" (not
-- accepted after 3 days, the chosen number is editable on each rule) and stops on acceptance, and
-- the existing "Quote follow-up" template (MKT-03) names the same trigger and stop.
--
-- Reversible: DROP TABLE quote_events, quote_items, quotes; restore automation_presets and
--             campaign_templates rows from a backup; DELETE FROM _sqlx_migrations WHERE version=346.

CREATE TABLE IF NOT EXISTS public.quotes (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id          uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id         uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    deal_id            uuid REFERENCES public.opportunities(id) ON DELETE SET NULL,
    root_id            uuid NOT NULL,
    version            integer NOT NULL DEFAULT 1 CHECK (version >= 1),
    parent_quote_id    uuid REFERENCES public.quotes(id) ON DELETE SET NULL,
    quote_number       text NOT NULL,
    status             text NOT NULL DEFAULT 'draft'
                       CHECK (status IN ('draft', 'sent', 'viewed', 'accepted', 'declined', 'expired')),
    currency           text NOT NULL DEFAULT 'USD',
    discount_cents     bigint NOT NULL DEFAULT 0 CHECK (discount_cents >= 0),
    tax_rate_bp        integer NOT NULL DEFAULT 0 CHECK (tax_rate_bp >= 0),
    subtotal_cents     bigint NOT NULL DEFAULT 0,
    tax_cents          bigint NOT NULL DEFAULT 0,
    total_cents        bigint NOT NULL DEFAULT 0,
    notes              text,
    terms              text,
    public_code        text NOT NULL,
    accepted_stage_id  uuid REFERENCES public.pipeline_stages(id) ON DELETE SET NULL,
    expires_at         timestamptz NOT NULL DEFAULT now() + interval '14 days',
    sent_at            timestamptz,
    viewed_at          timestamptz,
    accepted_at        timestamptz,
    declined_at        timestamptz,
    decline_reason     text,
    accepted_name      text,
    created_by         uuid,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    UNIQUE (root_id, version)
);
CREATE INDEX IF NOT EXISTS idx_quotes_tenant ON public.quotes (tenant_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_quotes_tenant_status ON public.quotes (tenant_id, status);
CREATE INDEX IF NOT EXISTS idx_quotes_contact ON public.quotes (tenant_id, contact_id);
CREATE INDEX IF NOT EXISTS idx_quotes_deal ON public.quotes (tenant_id, deal_id);
-- The customer link: one long random code per quote root, shared by every version.
CREATE INDEX IF NOT EXISTS idx_quotes_public_code ON public.quotes (public_code);
CREATE UNIQUE INDEX IF NOT EXISTS uq_quotes_root_public_code ON public.quotes (public_code, version);

ALTER TABLE public.quotes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.quotes FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.quotes;
CREATE POLICY tenant_isolation ON public.quotes
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.quote_items (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    quote_id         uuid NOT NULL REFERENCES public.quotes(id) ON DELETE CASCADE,
    position         integer NOT NULL DEFAULT 0,
    product_id       uuid REFERENCES public.products(id) ON DELETE SET NULL,
    name             text NOT NULL,
    description      text,
    quantity_milli   bigint NOT NULL DEFAULT 1000 CHECK (quantity_milli > 0),
    unit_price_cents bigint NOT NULL DEFAULT 0 CHECK (unit_price_cents >= 0),
    line_total_cents bigint NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_quote_items_quote ON public.quote_items (quote_id, position);

ALTER TABLE public.quote_items ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.quote_items FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.quote_items;
CREATE POLICY tenant_isolation ON public.quote_items
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

CREATE TABLE IF NOT EXISTS public.quote_events (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    quote_id    uuid NOT NULL REFERENCES public.quotes(id) ON DELETE CASCADE,
    root_id     uuid NOT NULL,
    version     integer NOT NULL DEFAULT 1,
    kind        text NOT NULL CHECK (kind IN ('created', 'version', 'sent', 'viewed', 'accepted',
                                              'declined', 'expired', 'question', 'not_accepted')),
    message     text,
    actor_name  text,
    detail      jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_quote_events_quote ON public.quote_events (tenant_id, quote_id, created_at);
CREATE INDEX IF NOT EXISTS idx_quote_events_root ON public.quote_events (root_id, created_at DESC);
-- SAME EVENT, ONE RESULT: sent / viewed / accepted / declined / expired happen once per quote
-- version, and not_accepted happens once per quote version per automation rule.
CREATE UNIQUE INDEX IF NOT EXISTS uq_quote_events_once
    ON public.quote_events (quote_id, kind, COALESCE(detail->>'rule_id', ''))
    WHERE kind IN ('sent', 'viewed', 'accepted', 'declined', 'expired', 'not_accepted');

ALTER TABLE public.quote_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.quote_events FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.quote_events;
CREATE POLICY tenant_isolation ON public.quote_events
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- The existing "Quote follow-up" automation type (kanban t_6adfc57b): starts when a quote is NOT
-- ACCEPTED after 3 days (the number is editable on each rule's trigger_config.days), steps land
-- 3, 5 and 7 days after the quote was sent, and it stops the moment the quote is accepted.
UPDATE public.automation_presets
   SET starts_when = jsonb_build_object(
           'trigger_type', 'QuoteNotAccepted',
           'label', 'Quote not accepted after 3 days',
           'trigger_config', jsonb_build_object('days', 3)),
       send_schedule_text = 'Starts 3 days after a quote is sent if it is still not accepted — then 3 more days later, then 5 after that',
       steps = COALESCE((
           SELECT jsonb_agg(
               jsonb_set(e, '{offset_minutes}',
                   to_jsonb(CASE ord WHEN 1 THEN 0 WHEN 2 THEN 2880 ELSE 5760 END)) ORDER BY ord)
             FROM jsonb_array_elements(steps) WITH ORDINALITY AS t(e, ord)
       ), steps)
 WHERE preset_key = 'quote-follow-up';

-- The existing "Quote follow-up" template (MKT-03) in every workspace: same trigger, and a stop on
-- acceptance beside the existing stop conditions.
UPDATE public.campaign_templates
   SET trigger_event = 'quote.not_accepted',
       description = 'Starts 3 days after a quote is sent if it has not been accepted: clarify, prove, then close the loop. Stops the moment the quote is accepted.',
       stop_conditions = CASE
           WHEN stop_conditions @> '["stop when the quote is accepted"]'::jsonb THEN stop_conditions
           ELSE stop_conditions || '["stop when the quote is accepted"]'::jsonb
       END,
       updated_at = now()
 WHERE code = 'MKT-03' AND name = 'Quote follow-up';
