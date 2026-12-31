-- 388 · an emailed answer is delivered to the customer, and a provider retry never doubles it
--
-- The reply-by-email proof (2026-12-31) showed the answer reached the TICKET and stopped there: the
-- customer heard nothing. Two things were missing, and both need storage:
--
--   * the answer has to be QUEUED to the customer from the workspace's own address, and
--   * a mail provider that retries the same message (the 500s while this was being built are exactly
--     that case) must add ONE answer, not one per delivery.
--
-- The Message-Id the provider gave us is the only identifier that survives a retry, so this table
-- remembers which provider message already became an answer. One row per (workspace, Message-Id).

CREATE TABLE IF NOT EXISTS helpdesk_reply_deliveries (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL,
    ticket_id   uuid NOT NULL,
    message_id  text NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS helpdesk_reply_deliveries_once
    ON helpdesk_reply_deliveries (tenant_id, message_id);

CREATE INDEX IF NOT EXISTS helpdesk_reply_deliveries_ticket
    ON helpdesk_reply_deliveries (ticket_id);

ALTER TABLE public.helpdesk_reply_deliveries ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.helpdesk_reply_deliveries FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.helpdesk_reply_deliveries;
CREATE POLICY tenant_isolation ON public.helpdesk_reply_deliveries
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE helpdesk_reply_deliveries IS
  'Which provider Message-Ids already became an emailed answer on a ticket — a retry adds one answer, never two.';
