-- RLS batch 7: platform-shared rows are READ-ONLY to a tenant — including DELETE.
--
-- WHY: migration 290 made the platform (tenant-less) email templates and the one platform business
-- profile readable again, because every new account falls back to them. It did that with ONE
-- `FOR ALL` policy whose USING arm is
--     tenant_id = <scope> OR tenant_id IS NULL OR app.service = 'on'
-- PostgreSQL applies a FOR ALL policy's USING expression to SELECT, UPDATE **and DELETE**, and a
-- DELETE has no WITH CHECK to save it. So the same arm that lets a tenant READ the platform
-- template also let it DELETE it.
--
-- MEASURED 2026-12-11, as the app role (`app_coreswiftcrm`, owns nothing, no BYPASSRLS) inside a
-- real customer tenant scope (set_config('app.tenant_id', <a live tenant>, true), app.service off),
-- in a rolled-back transaction:
--     select count(*) from email_templates where tenant_id is null           -> 9   (read: fixed)
--     select count(*) from email_templates where tenant_id = <other tenant>   -> 0   (isolation holds)
--     insert ... values (<other tenant>)                                     -> refused by RLS
--     update email_templates set subject='HIJACK' where tenant_id is null     -> refused (WITH CHECK)
--     DELETE FROM email_templates WHERE tenant_id IS NULL                     -> DELETE 9   <-- THE HOLE
-- Nine platform templates every new account uses, deletable from one tenant's scope. 290's own
-- comment asserts a tenant "can never edit, replace or delete one"; DELETE was the arm it missed.
-- No shipped tenant route deletes a template today (the generic delete is platform-admin only and
-- the booking arm filters on `aid`), so this was defence-in-depth lost, not yet an exploited path —
-- which is exactly what the standard's layer exists to prevent.
--
-- THE FIX: the read arm stays (owned rows OR platform rows), and write authority becomes
-- command-specific:
--     SELECT  USING      : tenant_id = scope OR tenant_id IS NULL OR service
--     INSERT  WITH CHECK : tenant_id = scope OR service                 (never a platform row)
--     UPDATE  USING      : tenant_id = scope OR service                 (never a platform row)
--             WITH CHECK : tenant_id = scope OR service
--     DELETE  USING      : tenant_id = scope OR service                 (never a platform row)
-- Service scope (the platform-admin console, boot backfills) keeps full authority, so the operator's
-- template editor is unchanged.
--
-- IDEMPOTENT BY CONSTRUCTION. The four policies replace the single one, so re-running this file
-- (a boot after an out-of-band apply, a replayed ledger, a lane that applied the same DDL) drops the
-- five possible names first and re-creates the four. A migration that could only run once would fail
-- a boot, and a failed boot is worse than the hole it was closing.
--
-- PROVED (rolled back, as the app role, in a live customer scope):
--     1 platform templates still READ                       -> 9
--     2 DELETE of a platform template                        -> 0 rows
--     3 UPDATE of a platform template                        -> 0 rows
--     4 SELECT of another tenant's template                  -> 0
--     5 INSERT of another tenant's row                       -> refused by RLS
--     6 INSERT / UPDATE / DELETE of the tenant's OWN template -> 1 / 1 / 0
--     policies per table                                       -> 4

BEGIN;

DROP POLICY IF EXISTS tenant_isolation ON email_templates;
DROP POLICY IF EXISTS tenant_isolation_read ON email_templates;
DROP POLICY IF EXISTS tenant_isolation_insert ON email_templates;
DROP POLICY IF EXISTS tenant_isolation_update ON email_templates;
DROP POLICY IF EXISTS tenant_isolation_delete ON email_templates;
CREATE POLICY tenant_isolation_read ON email_templates
    FOR SELECT
    USING (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR tenant_id IS NULL
        OR current_setting('app.service', true) = 'on'
    );
CREATE POLICY tenant_isolation_insert ON email_templates
    FOR INSERT
    WITH CHECK (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    );
CREATE POLICY tenant_isolation_update ON email_templates
    FOR UPDATE
    USING (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    )
    WITH CHECK (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    );
CREATE POLICY tenant_isolation_delete ON email_templates
    FOR DELETE
    USING (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    );

DROP POLICY IF EXISTS tenant_isolation ON business_profiles;
DROP POLICY IF EXISTS tenant_isolation_read ON business_profiles;
DROP POLICY IF EXISTS tenant_isolation_insert ON business_profiles;
DROP POLICY IF EXISTS tenant_isolation_update ON business_profiles;
DROP POLICY IF EXISTS tenant_isolation_delete ON business_profiles;
CREATE POLICY tenant_isolation_read ON business_profiles
    FOR SELECT
    USING (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR tenant_id IS NULL
        OR current_setting('app.service', true) = 'on'
    );
CREATE POLICY tenant_isolation_insert ON business_profiles
    FOR INSERT
    WITH CHECK (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    );
CREATE POLICY tenant_isolation_update ON business_profiles
    FOR UPDATE
    USING (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    )
    WITH CHECK (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    );
CREATE POLICY tenant_isolation_delete ON business_profiles
    FOR DELETE
    USING (
        tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid
        OR current_setting('app.service', true) = 'on'
    );

COMMIT;
