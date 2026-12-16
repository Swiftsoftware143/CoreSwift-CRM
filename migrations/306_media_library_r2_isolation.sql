-- 306 — MEDIA ISOLATION: media bytes move to Cloudflare R2 under
-- `coreswift/<account_id>/<asset_id>.<ext>` (kanban t_432a046b, David 2026-12-16).
--
-- Every account's media sits under its own object prefix inside the app's private bucket
-- (sws-training-coreswift, the bucket this app already owns). The database carries metadata plus
-- `r2_key` ONLY — the `bytes` column is dropped so no image can ever live in Postgres or on local
-- disk again. Reads, signed URLs, lists and deletes are scoped by the caller's own tenant_id.
--
-- Measured live before this file: `media_assets` had 0 rows, so nothing had to be copied out of
-- the old `bytes` column.
--
-- Idempotent: safe on a re-run.

ALTER TABLE public.media_assets ADD COLUMN IF NOT EXISTS r2_key text;
ALTER TABLE public.media_assets DROP CONSTRAINT IF EXISTS media_assets_bytes_shape;
ALTER TABLE public.media_assets DROP COLUMN IF EXISTS bytes;

-- expand-of: r2_key is added by this file and every writer sets it; the table was empty at the
-- moment the old bytes column was dropped, so no live row is rewritten.
ALTER TABLE public.media_assets ALTER COLUMN r2_key SET NOT NULL;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'media_assets_r2_key_prefix') THEN
        ALTER TABLE public.media_assets
            ADD CONSTRAINT media_assets_r2_key_prefix
            CHECK (r2_key LIKE ('coreswift/' || tenant_id::text || '/' || id::text || '.%'));
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'media_assets_size_shape') THEN
        ALTER TABLE public.media_assets
            ADD CONSTRAINT media_assets_size_shape CHECK (byte_size > 0);
    END IF;
END $$;

CREATE UNIQUE INDEX IF NOT EXISTS idx_media_assets_r2_key
    ON public.media_assets (r2_key);

COMMENT ON COLUMN public.media_assets.r2_key IS
    'The private R2 object key: coreswift/<account_id>/<asset_id>.<ext>. Bytes live only in the app bucket; this row carries metadata and the key.';
