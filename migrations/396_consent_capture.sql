-- 396_consent_capture.sql — card t_7832c786 (CoreSwift consent layer: capture wording, version and
-- evidence on the public newsletter + lead forms).
--
-- Two additive tables, both tenant-protected (ENABLE + FORCE RLS, standard tenant_isolation policy):
--
--   * `consent_wording` — ONE editable consent sentence per (workspace, purpose), with the version
--     string the person saw. `newsletter` is shown on the public newsletter subscribe page and as
--     the newsletter box on the public lead form; `marketing` is the marketing box on that form.
--     The wording lives ONCE per account; editing it in one place changes what both public forms
--     show, and a changed word bumps `wording_version` (never an edit of the old version — the old
--     sentence stays on the capture rows it produced).
--
--   * `consent_captures` — one row per (submission, purpose): the exact sentence + version the
--     person was shown, the form id, the submission id (the evidence reference), the outcome
--     (`granted` when the box was ticked, `denied` when a yes/no was answered no), and where the
--     row stands with the shared consent service (`queued` → `sent`, or `refused` with the reason).
--     A row is written BEFORE the service is called, so a refused or unreachable service leaves the
--     grant queued and visible — it is never invented and never lost.
--
-- Additive only: no existing table is altered or dropped.
CREATE TABLE IF NOT EXISTS public.consent_wording (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    purpose         text NOT NULL,
    wording_text    text NOT NULL,
    wording_version text NOT NULL,
    revision        integer NOT NULL DEFAULT 1,
    updated_by      uuid REFERENCES users(id) ON DELETE SET NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT consent_wording_tenant_purpose UNIQUE (tenant_id, purpose),
    CONSTRAINT consent_wording_purpose CHECK (purpose IN ('newsletter', 'marketing')),
    CONSTRAINT consent_wording_text_len CHECK (char_length(btrim(wording_text)) BETWEEN 1 AND 600),
    CONSTRAINT consent_wording_version_len CHECK (char_length(wording_version) BETWEEN 1 AND 64)
);

CREATE TABLE IF NOT EXISTS public.consent_captures (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id          uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    submission_id      uuid NOT NULL,
    form_key           text NOT NULL,
    form_id            text NOT NULL,
    purpose            text NOT NULL CHECK (purpose IN ('newsletter', 'marketing')),
    channel            text NOT NULL DEFAULT 'email' CHECK (channel IN ('email')),
    address            text NOT NULL,
    outcome            text NOT NULL CHECK (outcome IN ('granted', 'denied')),
    wording_version    text NOT NULL,
    wording_text       text NOT NULL,
    captured_at        timestamptz NOT NULL DEFAULT now(),
    actor_kind         text NOT NULL DEFAULT 'person',
    actor_reference    text NOT NULL,
    evidence_reference text NOT NULL,
    contact_id         uuid,
    consent_event_id   uuid,
    engagement_id      uuid,
    sync_state         text NOT NULL DEFAULT 'queued' CHECK (sync_state IN ('queued', 'sent', 'refused')),
    sync_attempts      integer NOT NULL DEFAULT 0,
    last_error         text,
    synced_at          timestamptz,
    created_at         timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT consent_captures_box UNIQUE (tenant_id, submission_id, purpose)
);

CREATE INDEX IF NOT EXISTS idx_consent_captures_tenant
    ON public.consent_captures (tenant_id, captured_at DESC);

-- The retry queue reads only queued rows, oldest first.
CREATE INDEX IF NOT EXISTS idx_consent_captures_queue
    ON public.consent_captures (updated_at)
    WHERE sync_state = 'queued';

ALTER TABLE public.consent_wording ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.consent_wording FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.consent_wording;
CREATE POLICY tenant_isolation ON public.consent_wording
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE public.consent_captures ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.consent_captures FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.consent_captures;
CREATE POLICY tenant_isolation ON public.consent_captures
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.consent_wording IS
    'One editable consent sentence + version per (workspace, purpose): the exact wording shown on the public newsletter and lead forms (migration 396, card t_7832c786). A changed word bumps wording_version.';
COMMENT ON TABLE public.consent_captures IS
    'Evidence rows written by the public capture forms: exact wording + version shown, form id, submission id (the evidence reference), outcome granted/denied, and the sync state with the shared consent service (queued → sent, or refused with the reason) (migration 396, card t_7832c786).';
