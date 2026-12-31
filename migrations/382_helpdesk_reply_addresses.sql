-- 382_helpdesk_reply_addresses.sql
-- REPLY-BY-EMAIL FOR THE SUPPORT DESK (David 2026-12-31).
--
-- A ticket notification that reaches a person's own mail app must be answerable there: they hit
-- Reply, type two lines, and it lands on the ticket instead of in a mailbox nobody reads.
--
-- The address is `reply+<token>@<the workspace's own inbound domain>`, and this table is what the
-- token names — one ticket, and the person it was sent to. Nothing about the ticket is encoded in
-- the address itself, so an address that leaks tells a stranger nothing, and a guessed address
-- cannot address another workspace's ticket: the token is a 128-bit uuid and the lookup is exact.
--
-- One row per address, so a reply can be traced to the notification it answers; `last_used_at` is
-- stamped when a reply actually arrives, and the row goes when the ticket does (ON DELETE CASCADE).

CREATE TABLE IF NOT EXISTS helpdesk_reply_addresses (
    token        text PRIMARY KEY,
    tenant_id    uuid        NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    ticket_id    uuid        NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
    user_id      uuid        REFERENCES users(id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz
);

CREATE INDEX IF NOT EXISTS idx_helpdesk_reply_addresses_ticket
    ON helpdesk_reply_addresses (ticket_id);

ALTER TABLE public.helpdesk_reply_addresses ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.helpdesk_reply_addresses FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.helpdesk_reply_addresses;
CREATE POLICY tenant_isolation ON public.helpdesk_reply_addresses
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE helpdesk_reply_addresses IS
  'One reply+<token>@domain address per ticket notification: what an agent answers threads back to the ticket.';
