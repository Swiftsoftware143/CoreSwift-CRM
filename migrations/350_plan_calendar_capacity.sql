-- 350_plan_calendar_capacity.sql — HOW MANY BOOKING CALENDARS EACH PLAN MAY CREATE
-- (David, 2026-12-29: "I want to be able to decide how many calendars can be created per plan ...
--  and as the admin I can change it at any time").
--
-- One column on `plan_capacity` (the table that already carries the sequence and playbook ceilings),
-- read at the moment a calendar is created — NOT a number in the code, so the operator can change it
-- from the console and the next attempt follows the new number with no deploy.
--   NULL  = no ceiling (unlimited)
--   0     = none allowed (a plan that does not sell booking calendars)
-- A per-workspace override also wins: `tenant_plans.feature_overrides->>'max_calendars'`.
--
-- Everything here is additive. Undo:
--   ALTER TABLE public.plan_capacity DROP COLUMN max_calendars;
--   DELETE FROM _sqlx_migrations WHERE version = 350;
ALTER TABLE public.plan_capacity ADD COLUMN IF NOT EXISTS max_calendars integer;

-- The opening numbers: free gets ONE (so a free sign-up can be onboarded and still feel the ceiling),
-- paid tiers scale, the two top tiers are generous rather than absent so a mistake is visible.
UPDATE public.plan_capacity pc
   SET max_calendars = v.n
  FROM (VALUES ('free', 1), ('inbox', 0), ('starter', 3), ('pro', 10),
               ('professional', 10), ('enterprise', 50), ('agency', 50)) AS v(slug, n)
 WHERE pc.plan_slug = v.slug
   AND pc.max_calendars IS NULL;
