-- 393_sms_suppressions.sql — card t_d9573c38 (consent layer G3: SMS gate + STOP/START)
--
-- CoreSwift's SMS path had no consent gate and no STOP/START handling: an inbound text carrying
-- STOP was only stored as an `sms.received` event, and the next text to that number went out
-- unchanged. This is the LOCAL do-not-text list every text sender consults before queueing and
-- again before the provider is called, kept beside the shared consent layer (which holds the
-- account-wide record and answers `contact-checks` for the phone).
--
-- One row per (workspace, number, scope):
--   scope 'sms'  — STOP / UNSUBSCRIBE: no more texts, other channels untouched.
--   scope 'all'  — STOPALL / "stop contacting me": no texts from any campaign of this workspace.
-- START lifts the active rows for the number (lifted_at is stamped, the row is kept as evidence
-- that the person once opted out and opted back in).
--
-- The phone is stored as the digits with a leading US "1" dropped from an 11-digit NANP number,
-- so "+1 202 555 0150" and "(202) 555-0150" are the SAME row. `contacts.sms_opt_in` is mirrored
-- to FALSE on STOP and back to TRUE on START, so the existing doors that read that column agree
-- with this list.
--
-- Additive only: no existing table is altered or dropped.
CREATE TABLE IF NOT EXISTS sms_suppressions (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    phone       text NOT NULL,
    scope       text NOT NULL DEFAULT 'sms' CHECK (scope IN ('sms', 'all')),
    reason      text NOT NULL CHECK (reason IN ('stop', 'stopall', 'unsubscribe', 'manual', 'provider')),
    source      text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    lifted_at   timestamptz,
    UNIQUE (tenant_id, phone, scope)
);

CREATE INDEX IF NOT EXISTS idx_sms_suppressions_lookup
    ON sms_suppressions (tenant_id, phone)
    WHERE lifted_at IS NULL;

ALTER TABLE public.sms_suppressions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.sms_suppressions FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.sms_suppressions;
CREATE POLICY tenant_isolation ON public.sms_suppressions
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.sms_suppressions IS
    'Local do-not-text list written by inbound STOP/STOPALL/UNSUBSCRIBE and read by every SMS sender before queueing and before the provider call (migration 393, card t_d9573c38). START lifts the active row.';
