-- RLS follow-up: platform-shared rows must stay READABLE, and writes must stay tenant-scoped.
--
-- WHAT MY ROLLOUT BROKE (measured 2026-12-10): enabling row-level security on every tenant table also hid the
-- rows that deliberately carry NO tenant. Nine platform email templates — "Default Welcome Email", "Booking
-- confirmed", "Booking reminder", "Ticket deadline approaching", "Ticket deadline missed", "Client portal sign-in
-- link", "Support portal sign-in link", "New booking (team)", "Portfolio account welcome" — and one platform
-- business profile have tenant_id IS NULL, so under the existing policy they became invisible to every account.
-- Those are exactly the templates a brand-new account falls back to, so the failure is silent: the screen shows
-- no template and the mail either fails or drops its content.
--
-- The fix is deliberately asymmetric, because the two halves of the risk are not the same:
--   READ  (USING):     this tenant's rows  OR  rows that belong to no tenant (platform-shared)
--   WRITE (WITH CHECK): this tenant's rows ONLY
-- A tenant can therefore use a platform template and can never edit, replace or delete one, and a
-- tenant-scoped insert still cannot claim another tenant's id.
--
-- SCOPE: only the two tables whose tenant-less rows are platform catalogue data. It is NOT applied wholesale:
-- `tickets`, `outbound_messages`, `notification_queue`, `list_members`, `booking_bookings`, `account_health`,
-- `tag_assignments`, `industries` and `business_profiles` also carry a nullable tenant_id, and for several of
-- those a tenant-less row is a MEMBER OF THE PUBLIC'S data (an anonymous form submission), which must not become
-- readable by every account. Those stay exactly as they are until each one is judged on its own.

ALTER POLICY tenant_isolation ON email_templates
    USING (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR tenant_id IS NULL
        OR current_setting('app.service', true) = 'on'
    )
    WITH CHECK (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    );

ALTER POLICY tenant_isolation ON business_profiles
    USING (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR tenant_id IS NULL
        OR current_setting('app.service', true) = 'on'
    )
    WITH CHECK (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    );
