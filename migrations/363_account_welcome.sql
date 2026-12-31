-- Migration 363 — ONE welcome per contact per account (kanban t_13b56431).
--
-- David 2026-12-28: "a person must not get multiple welcome emails." Measured the same day: the
-- app minted ONE welcome automation per LIST (480 across 9 accounts: 246 text + 234 email), so a
-- person added to three lists was queued three welcomes.
--
-- The welcome becomes ONE setting per ACCOUNT — a single `automation_rules` row per tenant
-- (`trigger_config.account_welcome = true`, no list), held to one row per account by the unique
-- index below. Its own `trigger_type` is `NewContact`: the welcome module fires it when a contact
-- ARRIVES in the account (creation, any source, or a list join when the account chose a list
-- audience) and never through the generic per-list dispatch.
--
-- 1. THE PER-CONTACT LEDGER (`contact_welcomes`). One row per (account, contact) — the PRIMARY KEY
--    is the idempotency: the engine CLAIMS it with INSERT .. ON CONFLICT DO NOTHING before it
--    queues a welcome, so a second list join, a re-add after removal or an import touching the same
--    person has nothing left to claim. A legacy per-list welcome rule that someone switches back on
--    reads and writes the SAME ledger, so it cannot send a second one either.
-- 2. RETIRE THE PER-LIST WELCOME RULES — left in DRAFT, never deleted: they are the evidence of
--    the defect and David has not asked for them to go. The list writer no longer mints one.
-- 3. ONE ACCOUNT-LEVEL WELCOME FOR EACH PORTFOLIO ACCOUNT, IN DRAFT (is_active = false) with the
--    bracketed draft copy. Nothing is sent until the account's own CEO writes the copy and turns it
--    on in the console: the code ships the machinery, never another business's words. Every other
--    account (existing or brand-new) starts with NO welcome at all and mints its own the first
--    time its owner saves the welcome screen.
--
-- Reversible: the retirement is a boolean flip (the rows are all still here, `list_id`-bound), the
-- new table and index drop cleanly.

-- 1. THE LEDGER ---------------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.contact_welcomes (
    tenant_id   uuid        NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    contact_id  uuid        NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    rule_id     uuid        REFERENCES public.automation_rules(id) ON DELETE SET NULL,
    channel     text        NOT NULL DEFAULT 'email',
    sent_at     timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, contact_id)
);

ALTER TABLE public.contact_welcomes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.contact_welcomes FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.contact_welcomes;
CREATE POLICY tenant_isolation ON public.contact_welcomes
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.contact_welcomes IS
    'ONE row per (account, contact): the contact has been welcomed in this account, or a welcome is claimed and queued (sent_at NULL). The PRIMARY KEY is the engine idempotency — every welcome path claims this row before queueing. Tenant table under tenant_isolation.';

-- 2. RETIRE THE PER-LIST WELCOME RULES (draft, not deleted) ------------------------------------

UPDATE public.automation_rules
   SET is_active = false, updated_at = now()
 WHERE list_id IS NOT NULL
   AND COALESCE(trigger_config->>'welcome', 'false') = 'true'
   AND is_active;

-- 3. ONE ACCOUNT-LEVEL WELCOME ROW PER PORTFOLIO ACCOUNT (draft copy) ---------------------------

CREATE UNIQUE INDEX IF NOT EXISTS ux_automation_rules_account_welcome
    ON public.automation_rules (tenant_id)
 WHERE (trigger_config->>'account_welcome') = 'true';

DO $$
DECLARE
    t           record;
    v_email_tpl uuid;
    v_sms_tpl   uuid;
BEGIN
    FOR t IN SELECT id FROM tenants WHERE COALESCE(is_portfolio, false) ORDER BY created_at LOOP
        IF EXISTS (SELECT 1 FROM automation_rules
                    WHERE tenant_id = t.id AND trigger_config->>'account_welcome' = 'true') THEN
            CONTINUE;
        END IF;
        INSERT INTO message_templates (tenant_id, name, channel, subject, body)
        VALUES (t.id, 'Account welcome email', 'email', 'Welcome to {{brand_name}}',
                E'Hi {{first_name}},\n\n[Draft — write the one welcome every new contact in this account receives. Replace this line with your own words before this email can be sent.]\n\n{{brand_name}}')
        RETURNING id INTO v_email_tpl;
        INSERT INTO message_templates (tenant_id, name, channel, subject, body)
        VALUES (t.id, 'Account welcome text', 'sms', NULL,
                '[Draft] Welcome to {{brand_name}}. Replace this line with your own text.')
        RETURNING id INTO v_sms_tpl;
        INSERT INTO automation_rules
            (id, tenant_id, name, description, trigger_type, trigger_config, action_type,
             action_config, is_active)
        VALUES
            (gen_random_uuid(), t.id, 'Account welcome — every new contact',
             'ONE welcome per contact in this account: whichever list they join first, or however they arrive, they get this once. Off until you write the copy and switch it on.',
             'NewContact',
             jsonb_build_object(
                 'welcome', true,
                 'account_welcome', true,
                 'channel', 'email',
                 'delay_seconds', 0,
                 'audience', 'everyone',
                 'list_ids', '[]'::jsonb),
             'send_email',
             jsonb_build_object(
                 'template_id', v_email_tpl::text,
                 'email_template_id', v_email_tpl::text,
                 'sms_template_id', v_sms_tpl::text),
             false);
    END LOOP;
END $$;
