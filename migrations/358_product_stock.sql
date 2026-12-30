-- 358_product_stock.sql — Card 14 (kanban t_c794675f): the public gallery's checkout.
--
-- STOCK ON AN ITEM. `stock_remaining` is how many are left. NULL = not tracked (unlimited) — the
-- behaviour every existing product already has, so nothing changes for them. A number = units left;
-- the checkout reserves one atomically (a guarded UPDATE in the checkout transaction) so two
-- people can never buy the last one. Nulling it switches tracking off again (unlimited).
ALTER TABLE products
    ADD COLUMN IF NOT EXISTS stock_remaining integer
        CHECK (stock_remaining IS NULL OR stock_remaining >= 0);
