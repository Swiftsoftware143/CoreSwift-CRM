-- 272_campaign_signature.sql — a campaign (a tag/booking-triggered email SEQUENCE) carries its OWN
-- signature, the same way an automation rule does.
--
-- Why (kanban t_f88afff0, David 2026-12-08): "signatures must be … usable in every automation (a
-- DIFFERENT signature per automation)". A sequence is an automation: the reminder ladder must sign as
-- the booking desk while the review request signs as the owner. Migration 270 created the library
-- (`email_signatures`) and the chain `automation -> broadcast -> workspace default -> none`; this
-- column is the campaign rung of that chain. NULL means "use the workspace default", so every
-- existing campaign keeps sending exactly what it sent before.
--
-- ON DELETE SET NULL: deleting a signature from the library silently returns a campaign to the
-- workspace default rather than breaking the sequence.
--
-- Idempotent: ADD COLUMN IF NOT EXISTS.

ALTER TABLE email_campaigns
    ADD COLUMN IF NOT EXISTS signature_id uuid REFERENCES email_signatures(id) ON DELETE SET NULL;

COMMENT ON COLUMN email_campaigns.signature_id IS
  'The signature this sequence appends at send time; NULL = the workspace default (kanban t_f88afff0).';
