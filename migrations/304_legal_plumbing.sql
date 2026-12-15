-- 304 — LEGAL LIBRARY PLUMBING (David fleet rule 2026-12-15; bus seq 6129).
--
-- One resolver, every surface: `surface override -> item override -> account default -> sample`.
-- A consumer surface (campaign terms, checkout/ack line, email footer, SMS legal line,
-- landing-page footer, consent banner, reward terms, affiliate disclosure) stores EITHER a
-- reference to a document kind (declared in code) OR an explicit override here — never its own copy.
-- Every account is pre-populated with sample legal text by the boot/list pass so the console never
-- opens an empty page; the resolver also falls back to the same sample text.
--
-- Idempotent: safe on a re-run.

CREATE TABLE IF NOT EXISTS public.legal_surface_overrides (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    surface    text NOT NULL,
    doc_key    text NOT NULL DEFAULT '',
    title      text,
    body       text NOT NULL DEFAULT '',
    ack_line   text,
    updated_by uuid REFERENCES users(id) ON DELETE SET NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    created_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT legal_surface_overrides_tenant_surface UNIQUE (tenant_id, surface),
    CONSTRAINT legal_surface_overrides_surface_shape CHECK (surface ~ '^[a-z][a-z0-9_]{1,63}$')
);

CREATE INDEX IF NOT EXISTS idx_legal_surface_overrides_tenant
    ON public.legal_surface_overrides (tenant_id);

COMMENT ON TABLE public.legal_surface_overrides IS
    'Explicit per-surface legal overrides only. Absent = the surface references the account default for its document kind (fleet legal library plumbing, migrations/304).';

ALTER TABLE public.legal_surface_overrides ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.legal_surface_overrides FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.legal_surface_overrides;
CREATE POLICY tenant_isolation ON public.legal_surface_overrides
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
