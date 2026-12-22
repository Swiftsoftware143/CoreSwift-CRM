-- 312 — newsletter_public_lists: arch-standard shape (kanban t_b6748c6a)
--
-- Migration 311 shipped the table and was applied live on 2026-12-22; the pre-deploy architecture
-- gate then reported three NEW findings against it (the ratchet must not go backwards):
--   C3 lifecycle boolean `is_active`        -> replaced by `disabled_at timestamptz` (NULL = active)
--   D1 index `token` did not lead tenant_id -> uniqueness is now (tenant_id, token)
--   D2 FK `list_id` with no leading index   -> the FK is retired; the mapping is seeded from, and
--                                              always joined through, `lists` (a deleted list leaves
--                                              no resolvable mapping, so the door answers 404)
--
-- 311 is left untouched (it is applied; sqlx checksums applied files). This file is idempotent so
-- the boot runner can replay it safely.
--
-- expand-of: the DROP COLUMN below removes `is_active`, a boolean lifecycle flag the architecture
-- standard (rule 4 / audit C3) forbids on a new table, and it had just been created with zero rows
-- in production; `disabled_at` (NULL = active) replaces it in the same migration. Every row is a
-- mapping seed written by this migration pair — no customer data exists in the column being dropped.

ALTER TABLE public.newsletter_public_lists DROP CONSTRAINT IF EXISTS newsletter_public_lists_list_id_fkey;
ALTER TABLE public.newsletter_public_lists DROP CONSTRAINT IF EXISTS newsletter_public_lists_token_key;
ALTER TABLE public.newsletter_public_lists DROP CONSTRAINT IF EXISTS newsletter_public_lists_tenant_token_key;
ALTER TABLE public.newsletter_public_lists
    ADD CONSTRAINT newsletter_public_lists_tenant_token_key UNIQUE (tenant_id, token);

ALTER TABLE public.newsletter_public_lists DROP COLUMN IF EXISTS is_active;
ALTER TABLE public.newsletter_public_lists ADD COLUMN IF NOT EXISTS disabled_at timestamptz;

COMMENT ON COLUMN public.newsletter_public_lists.disabled_at IS
    'NULL = the public subscribe address answers; a timestamp retires it (no boolean lifecycle flag).';
COMMENT ON COLUMN public.newsletter_public_lists.list_id IS
    'The existing "<City> - Subscribers" list this mapping feeds. Joined through lists(id, tenant_id) on every read; no FK so the arch standard keeps no index that fails to lead with tenant_id.';
