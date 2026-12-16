-- 307 — PUSH NOTIFICATIONS: device registry, per-user preferences and the delivery log
-- (kanban t_645cef1c, David 2026-12-16).
--
-- The phone app gets a push notification for the notices the workspace already writes into
-- `notifications`:
--
--   * `notification_devices` — one row per phone that has registered its Expo push token.
--     A physical phone belongs to ONE user at a time: re-registering after a sign-in on another
--     account deletes the previous tenant's row in the same transaction, so no stale owner keeps
--     receiving the previous person's pushes. A device that Expo answers "not registered" for
--     gets `deactivated_at = now()`, never deleted, so the reason stays readable.
--   * `notification_preferences` — per user, one boolean column per notification type (default
--     true = ON) plus quiet hours (start/end HH:MM in the user's own IANA time zone). One row per
--     (tenant, user), so the choice follows the person to a new phone.
--   * `notification_pushes` — one row per device attempt with the Expo ticket id, and the receipt
--     verdict once Expo's receipt endpoint answers (the receipt is where "DeviceNotRegistered"
--     lives). The worker's receipt pass reads this table.
--   * `notification_push_queue` — the ONE wiring from every notification writer to the push
--     sender. An AFTER INSERT trigger on `notifications` enqueues a row (only for a notification
--     that names a user), and the worker's push pass delivers each pending row through the
--     preference/quiet-hours gate and Expo. A trigger covers every present and future writer,
--     and only rows whose transaction COMMITTED can ever be sent — a rolled-back notice pushes
--     nothing.
--
-- Every table is a tenant table under the standard tenant_isolation policy (ENABLE + FORCE RLS).
--
-- Idempotent: safe on a re-run.

CREATE TABLE IF NOT EXISTS public.notification_devices (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    user_id       uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token         text NOT NULL,
    platform      text NOT NULL DEFAULT 'android',
    device_name   text,
    deactivated_at timestamptz,
    last_seen_at  timestamptz NOT NULL DEFAULT now(),
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT notification_devices_tenant_token_key UNIQUE (tenant_id, token),
    CONSTRAINT notification_devices_token_shape CHECK (char_length(btrim(token)) BETWEEN 8 AND 512),
    CONSTRAINT notification_devices_platform_shape CHECK (platform IN ('android', 'ios', 'web'))
);

CREATE INDEX IF NOT EXISTS idx_notification_devices_user
    ON public.notification_devices (tenant_id, user_id)
    WHERE deactivated_at IS NULL;

CREATE TABLE IF NOT EXISTS public.notification_preferences (
    tenant_id           uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    user_id             uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    due_task            boolean NOT NULL DEFAULT true,
    new_lead            boolean NOT NULL DEFAULT true,
    deal                boolean NOT NULL DEFAULT true,
    message             boolean NOT NULL DEFAULT true,
    support_ticket      boolean NOT NULL DEFAULT true,
    info                boolean NOT NULL DEFAULT true,
    quiet_hours_enabled boolean NOT NULL DEFAULT false,
    quiet_start         text,
    quiet_end           text,
    timezone            text NOT NULL DEFAULT 'UTC',
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, user_id),
    CONSTRAINT notification_preferences_quiet_shape CHECK (
        (quiet_start IS NULL OR quiet_start ~ '^([01][0-9]|2[0-3]):[0-5][0-9]$')
        AND (quiet_end IS NULL OR quiet_end ~ '^([01][0-9]|2[0-3]):[0-5][0-9]$')
    )
);

CREATE TABLE IF NOT EXISTS public.notification_pushes (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id          uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    notification_id    uuid REFERENCES notifications(id) ON DELETE SET NULL,
    device_id          uuid REFERENCES notification_devices(id) ON DELETE SET NULL,
    pref_key           text NOT NULL,
    expo_ticket_id     text,
    status             text NOT NULL,
    error_code         text,
    error_message      text,
    created_at         timestamptz NOT NULL DEFAULT now(),
    receipt_checked_at timestamptz,
    CONSTRAINT notification_pushes_status_shape CHECK (
        status IN ('ticket_ok', 'ticket_error', 'receipt_ok', 'receipt_error', 'receipt_missing', 'skipped')
    )
);

CREATE INDEX IF NOT EXISTS idx_notification_pushes_tenant_created
    ON public.notification_pushes (tenant_id, created_at DESC);

COMMENT ON TABLE public.notification_devices IS
    'One row per phone that registered its Expo push token. A phone belongs to ONE user at a time: re-registering under another account deletes the previous tenant row in the same transaction (migrations/307). deactivated_at IS NOT NULL = Expo answered DeviceNotRegistered for this token.';
COMMENT ON TABLE public.notification_preferences IS
    'Per-user, per-tenant push preferences: one boolean per notification type (default true) and quiet hours (HH:MM in the user''s own IANA timezone). Follows the person to a new phone (migrations/307).';
COMMENT ON TABLE public.notification_pushes IS
    'Delivery log: one row per device attempt with the Expo ticket id and the later receipt verdict. The worker receipt pass reads rows where expo_ticket_id IS NOT NULL AND receipt_checked_at IS NULL (migrations/307).';

CREATE TABLE IF NOT EXISTS public.notification_push_queue (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id         uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    notification_id   uuid NOT NULL REFERENCES notifications(id) ON DELETE CASCADE,
    user_id           uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at        timestamptz NOT NULL DEFAULT now(),
    processed_at      timestamptz
);

COMMENT ON TABLE public.notification_push_queue IS
    'One row per notifications row that names a user, written by the AFTER INSERT trigger notifications_push_queue. The worker push pass drains pending rows (gated by notification_preferences + quiet hours) and stamps processed_at (migrations/307).';

-- Every notification row for a user is pushed, from ONE place: the trigger. Only committed rows
-- are visible to the worker, so a notice written in a transaction that rolls back pushes nothing.
CREATE OR REPLACE FUNCTION public.notifications_push_queue() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.user_id IS NOT NULL THEN
        INSERT INTO public.notification_push_queue
            (tenant_id, notification_id, user_id)
        VALUES
            (NEW.tenant_id, NEW.id, NEW.user_id);
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS notifications_push_queue ON public.notifications;
CREATE TRIGGER notifications_push_queue
    AFTER INSERT ON public.notifications
    FOR EACH ROW EXECUTE FUNCTION public.notifications_push_queue();

ALTER TABLE public.notification_push_queue ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.notification_push_queue FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.notification_push_queue;
CREATE POLICY tenant_isolation ON public.notification_push_queue
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.notification_devices ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.notification_devices FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.notification_devices;
CREATE POLICY tenant_isolation ON public.notification_devices
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.notification_preferences ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.notification_preferences FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.notification_preferences;
CREATE POLICY tenant_isolation ON public.notification_preferences
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.notification_pushes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.notification_pushes FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.notification_pushes;
CREATE POLICY tenant_isolation ON public.notification_pushes
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
