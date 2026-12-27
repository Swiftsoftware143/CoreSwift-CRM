-- 326_fk_leading_column_indexes.sql — the leading-column index every FK owes (arch rule 6 / D2)
-- (kanban t_4370f18c; the audit pack drifted D2 111 -> 115 on migrations 323 + 324, which every
--  deploy's arch-gate now refuses).
--
-- MEASURED before this migration (scripts/arch/fleet_audit.sql, D2 arm):
--   product_mappings.product_id      — index led with tenant_id, FK column not leading
--   subscriptions.contact_id         — index led with tenant_id, FK column not leading
--   subscriptions.product_id         — no index at all
--   purchases.subscription_id        — partial index led with tenant_id, FK column not leading
-- Those four FK columns have no leading-column index, so the audit pack reports 4 NEW D2 findings
-- against the frozen baseline (111) and the deploy gate aborts before staging.
--
-- WHAT THIS ADDS (additive; idempotent; safe to re-run): one index per flagged FK column, with the
-- FK column as the LEADING column — exactly what rule 6 asks for (deletes/updates on the parent
-- product / contact / subscription no longer scan the child table).
--
-- WHY NOT A BASELINE RE-FREEZE: the ratchet is the fleet standard's reminder, not a counter to
-- bump. The three tables are tiny (0 / 0 / 2 rows measured 2026-12-27), so the indexes cost
-- nothing and the gate returns to 111 without writing the debt into audit-baseline.tsv.

CREATE INDEX IF NOT EXISTS product_mappings_product_idx
    ON public.product_mappings (product_id);

CREATE INDEX IF NOT EXISTS subscriptions_contact_idx
    ON public.subscriptions (contact_id);

CREATE INDEX IF NOT EXISTS subscriptions_product_idx
    ON public.subscriptions (product_id);

CREATE INDEX IF NOT EXISTS purchases_subscription_fk_idx
    ON public.purchases (subscription_id);
