-- Audit gap 7.20: the free account Agent Hub asks for when a client picks booking mode.
-- external_ref is the Hub's own id for the business, so asking twice finds the same account.
CREATE TABLE IF NOT EXISTS public.hub_accounts (
    external_ref    text PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    calendar_id     uuid REFERENCES public.booking_calendars(id) ON DELETE SET NULL,
    api_key_id      uuid REFERENCES public.personal_api_keys(id) ON DELETE SET NULL,
    owner_user_id   uuid REFERENCES public.users(id) ON DELETE SET NULL,
    owner_email     text NOT NULL,
    welcome_sent_at timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_hub_accounts_tenant ON public.hub_accounts (tenant_id);
ALTER TABLE public.hub_accounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.hub_accounts FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.hub_accounts;
CREATE POLICY tenant_isolation ON public.hub_accounts
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

INSERT INTO public.admin_settings (key, value, description, updated_at)
VALUES ('hub_welcome_email_enabled', 'false'::jsonb,
        'Send the welcome email to owners of accounts Agent Hub creates. OFF until David says so.', now())
ON CONFLICT (key) DO NOTHING;
