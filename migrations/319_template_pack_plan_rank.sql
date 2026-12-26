-- 319_template_pack_plan_rank.sql — a template pack (category row) can be assigned to a PLAN.
--
-- Muse seq 9631: "Templates merge placeholders editable, assign per plan, fix tokens." The eight
-- vertical packs are category ROWS (editable name), and until now the only plan entitlement was the
-- per-template `campaign_templates.min_plan_rank`. This adds ONE additive, defaulted column so a
-- pack's plan requirement is data an operator can change — the install gate reads
-- GREATEST(template rank, pack rank) so either row can raise the floor for a whole pack at once.
--
-- Additive and defaulted: every existing category row keeps rank 0 (no change for any workspace).

ALTER TABLE template_categories
    ADD COLUMN IF NOT EXISTS min_plan_rank INTEGER NOT NULL DEFAULT 0;

COMMENT ON COLUMN template_categories.min_plan_rank IS
    'Lowest plan rank that may install any template in this category (pack). 0=Free, 1=Starter, 2=Professional, 3=Enterprise; the install gate uses the higher of this and the template own min_plan_rank.';
