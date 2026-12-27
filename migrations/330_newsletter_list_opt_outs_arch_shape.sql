-- 330 — newsletter_list_opt_outs: arch-standard shape (kanban t_a332b4b2)
--
-- Migration 329 shipped the table and applied live on 2026-12-27 (boot, ledger 329). The
-- pre-deploy architecture gate then reported ONE new finding against it (the ratchet must not go
-- backwards) — the same class migration 312 retired for newsletter_public_lists:
--   D2 FK `list_id` with no leading-column index (the unique key leads with tenant_id) -> the FK
--      is RETIRED; `list_id` stays a plain uuid joined through `lists(id, tenant_id)` on every
--      read (a deleted list leaves no resolvable mapping).
--
-- A plain `(list_id)` index was tried first and traded D2 for D1 (`index does not lead with
-- tenant_id`), so it is dropped here too — the standard accepts neither. 329 is APPLIED and is
-- never edited; this file is idempotent so a boot replay is safe, and it is a no-op on a fresh
-- database that never had the index.

DROP INDEX IF EXISTS public.idx_newsletter_list_opt_outs_list;
ALTER TABLE public.newsletter_list_opt_outs
    DROP CONSTRAINT IF EXISTS newsletter_list_opt_outs_list_id_fkey;

COMMENT ON COLUMN public.newsletter_list_opt_outs.list_id IS
    'The city newsletter list ("<City> - Subscribers") this opt-out was made on. Joined through lists(id, tenant_id) on every read; no FK so the arch standard keeps no index that fails to lead with tenant_id.';
