-- 305 — the per-account MEDIA LIBRARY (kanban t_0db3e0ed, David fleet standard 2026-12-15).
--
-- A workspace stores its account-level images ONCE here — the branding logo, email images and
-- avatars — and every surface REFERENCES the asset's stable public address instead of copying
-- the bytes. Replacing an asset's bytes keeps its id and address, so every page, email and
-- avatar already pointing at it shows the new picture with no edit on each item.
--
--   * `media_assets` is keyed `(tenant_id, name)`; `purpose` is one of logo / email_image /
--     avatar / general. Bytes live in the row (same reason as `tenant_logos`: the container only
--     holds its release binary and `migrations/`, so a file written at run time dies on restart).
--   * `is_published` gates the anonymous read `/api/public/media/:id`: an unpublished draft is
--     never served to anyone else (404), while the console (session or workspace API key) can
--     always preview its own account's drafts.
--   * Tenant table under the standard tenant_isolation policy (ENABLE + FORCE row-level security).
--
-- Idempotent: safe on a re-run.

CREATE TABLE IF NOT EXISTS public.media_assets (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name         text NOT NULL,
    purpose      text NOT NULL DEFAULT 'general',
    content_type text NOT NULL,
    bytes        bytea NOT NULL,
    byte_size    integer NOT NULL DEFAULT 0,
    width_px     integer,
    height_px    integer,
    is_published boolean NOT NULL DEFAULT false,
    version      integer NOT NULL DEFAULT 1,
    created_by   uuid REFERENCES users(id) ON DELETE SET NULL,
    updated_by   uuid REFERENCES users(id) ON DELETE SET NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT media_assets_tenant_name UNIQUE (tenant_id, name),
    CONSTRAINT media_assets_name_shape CHECK (char_length(btrim(name)) BETWEEN 1 AND 120),
    CONSTRAINT media_assets_purpose_shape CHECK (purpose IN ('logo', 'email_image', 'avatar', 'general')),
    CONSTRAINT media_assets_content_type_shape
        CHECK (content_type IN ('image/png', 'image/jpeg', 'image/gif', 'image/webp')),
    CONSTRAINT media_assets_bytes_shape CHECK (octet_length(bytes) > 0 AND byte_size = octet_length(bytes))
);

CREATE INDEX IF NOT EXISTS idx_media_assets_tenant
    ON public.media_assets (tenant_id, created_at DESC);

COMMENT ON TABLE public.media_assets IS
    'Per-account media library: logos, email images and avatars stored ONCE per workspace. Every surface references the asset''s stable /api/public/media/<id> address; replacing the bytes keeps the id so every surface updates. Unpublished assets are never served anonymously. Tenant table under the standard tenant_isolation policy (migrations/305).';
COMMENT ON COLUMN public.media_assets.is_published IS
    'true = the anonymous read /api/public/media/<id> may serve these bytes. false = draft: only this workspace''s console session or API key can read it.';

ALTER TABLE public.media_assets ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.media_assets FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.media_assets;
CREATE POLICY tenant_isolation ON public.media_assets
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
