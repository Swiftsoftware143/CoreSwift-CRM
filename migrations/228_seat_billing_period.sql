-- 228: every plan seat used to omit the billing period, so `tenant_plans` fell back to its
-- `current_period_starts_at DEFAULT now()` / `current_period_ends_at DEFAULT now()` pair and the
-- period had ZERO length (`ends = starts`). On the customer's bill panel that reads as "the period
-- this plan was paid for ended on <the day it started>", and the account export / MCP subscription
-- read hands an API consumer a period that ended the moment it began.
--
-- The seats now write a real period (free = perpetual, 100 years, the same convention
-- `cancel_subscription` writes; paid = one monthly cycle, the same convention
-- `create_subscription` writes). This file repairs the rows the old default already wrote.
--
-- Only DEGENERATE periods are touched (`ends <= starts`), and the plan's own price decides the
-- length, so a live paid period and every non-degenerate row are left exactly as they are.
UPDATE tenant_plans tp
   SET current_period_starts_at = COALESCE(tp.current_period_starts_at, NOW()),
       current_period_ends_at   = COALESCE(tp.current_period_starts_at, NOW())
         + CASE WHEN p.price_monthly = 0
                THEN INTERVAL '100 years'
                ELSE INTERVAL '1 month' END,
       updated_at = NOW()
  FROM plans p
 WHERE p.id = tp.plan_id
   AND tp.status IN ('active', 'trialing')
   AND tp.current_period_ends_at <= tp.current_period_starts_at;
