-- RLS batch 4 (ARCHITECTURE.md v1, decision 4 "tenant isolation is defence in depth").
--
-- WHY THESE TWO TABLES: they are the last no-`tenant_id` tables that hold CREDENTIAL material, and
-- neither carried a policy. Measured 2026-12-11 (tenant scope = any customer's workspace, app role):
--
--   select count(*) from inbound_webhook_tokens            -> 5 rows, each a 50-char delivery token
--   select length(value->>'webhook_token') from admin_settings where key='email'
--                                                          -> 48  (the PLATFORM INBOUND WEBHOOK TOKEN)
--
-- So every signed-in customer could read the bearer token this install authenticates its inbound
-- mail route with (`/api/v1/webhooks/mailgun/inbound?t=<token>`). With it they could POST forged
-- inbound mail into ANY workspace's shared inbox: spoofed senders, fake tickets, fake delivery
-- events. `admin_settings` also carries `operator_alert_email` (operator PII) in the same row, and
-- `inbound_webhook_tokens` is the replay ledger those signed deliveries are claimed against.
--
-- WHY KEY-SCOPED ON `admin_settings`, SERVICE-ONLY ON `inbound_webhook_tokens`:
-- * `inbound_webhook_tokens` has no tenant caller at all. Its only writer/reader is the inbound
--   receiver (`src/private_email/webhook_handler.rs`, a PUBLIC route -> declared Service scope) and
--   the boot cleanup. So the honest predicate is "declared system work only", exactly like
--   `auth_attempt_guards` (migrations/286).
-- * `admin_settings` is a shared key/value table: 6 of its 7 rows are legitimate tenant-readable
--   settings (billing words, site settings, provisioning flags, the last mail-event stamp). Only the
--   `email` row is operator/secret state. A blanket service-only policy would blank those six for
--   every screen, so the predicate is keyed on the row's OWN `key` column: a tenant scope keeps
--   every row it had, and loses the `email` row (the token, the sealed api_key envelope, the
--   operator alert address).
--
-- WHY THIS CANNOT BREAK A SEND: the platform transport is read by
-- `src/communications/platform_mail_config.rs`, and that module's two readers (`stored`,
-- `ensure_webhook_token`) are wrapped in the declared Service scope in the SAME change, because the
-- platform mail transport is platform config, never tenant data. Its write surface (the admin Email
-- Provider panel) already runs inside the platform-admin gate's Service scope
-- (`src/admin_actions/mod.rs`).
--
-- WHY IT BINDS: the application connects as `app_coreswiftcrm` (owns no table, no BYPASSRLS). FORCE
-- is set for symmetry with the tenant tables; the owner role (`swift`) is a superuser, so
-- migrations and owner-pool maintenance bypass it exactly as before.
--
-- GLOBAL_TABLES is unchanged: `src/db.rs` still lists both tables as no-`tenant_id` tables (true).
-- That allowlist is the boot gate's column requirement, not an RLS exemption.

ALTER TABLE inbound_webhook_tokens ENABLE ROW LEVEL SECURITY;
ALTER TABLE inbound_webhook_tokens FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS inbound_webhook_tokens_service_only ON inbound_webhook_tokens;
CREATE POLICY inbound_webhook_tokens_service_only ON inbound_webhook_tokens
    USING (current_setting('app.service', true) = 'on')
    WITH CHECK (current_setting('app.service', true) = 'on');

COMMENT ON TABLE inbound_webhook_tokens IS
    'Replay ledger for signed inbound deliveries (provider token -> first receipt). Credential '
    'material: RLS limits every read and write to declared system work; no tenant scope can read a '
    'live delivery token (migrations/287).';

ALTER TABLE admin_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE admin_settings FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS admin_settings_operator_row_service_only ON admin_settings;
CREATE POLICY admin_settings_operator_row_service_only ON admin_settings
    FOR ALL
    USING (
        current_setting('app.service', true) = 'on'
        OR key <> 'email'
    )
    WITH CHECK (
        current_setting('app.service', true) = 'on'
        OR key <> 'email'
    );

COMMENT ON TABLE admin_settings IS
    'Platform key/value settings. Every row is tenant-readable EXCEPT `email`, which holds the '
    'inbound webhook bearer token and the operator alert address: that row is service-only '
    '(migrations/287).';
