-- The $1 Inbox plan goes on sale (kanban t_2df7f335).
--
-- Migration 137 inserted the plan with `is_active = false` ON PURPOSE: nothing sold it
-- and the marketing page asked visitors to join a waitlist for a plan that already
-- existed. The card's guard was a card-checkout link; that whole concept was retired by
-- migration 241 (payment readiness now reads per-plan processors, and a paid plan is
-- bought by ASKING — the operator switches the workspace on). The Inbox plan's own
-- module assignment was already complete (private_email only; 1 mailbox, 1 domain,
-- email_sending on, 5 GB storage, 10 years of history), so the only thing between a
-- customer and the $1 mailbox was this flag and a tier card on the price list.
--
-- The price list publishes a plan's ceilings from its `features` blob (the same record
-- the console prints), so the mail storage the GATE enforces — 5120 MB in
-- `plan_module_features.email_storage_mb` — is mirrored here. Without it the tier card
-- had no truthful storage line to render.
--
-- Idempotent: on an install that is already on sale this statement changes nothing.
UPDATE plans
   SET is_active = true,
       features = features || jsonb_build_object('email_storage_mb', 5120),
       updated_at = now()
 WHERE slug = 'inbox'
   AND (is_active = false OR NOT (features ? 'email_storage_mb'));
