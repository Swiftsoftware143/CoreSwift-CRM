-- A CAMPAIGN IS ONE JOURNEY WITH THREE ARMS: the reminder ladder, the booking arm and the no-show arm
-- (David, 2026-12-04; kanban t_188484de).
--
-- WHY THIS EXISTS. A prospect campaign was ONE flat ladder of steps numbered 1..N, and every step was
-- sent in order on a day delay. The onboarding chain therefore had to live in THREE separate campaigns
-- (a ladder, "Demo Booked - Confirmation", "Demo No-Show - Re-book") because a step inside the ladder
-- could not be conditional on an EVENT. The operator's table of contents for one product was scattered
-- across three campaigns, and the writer filling the copy had to know which of the three a given email
-- belonged to.
--
-- The journey is now explicit: every step carries a `phase`, and an enrolment carries the phase it is
-- working through, so one campaign can hold all eight slots of a product's story and still send only
-- the arm that applies:
--
--   * `ladder`        - the chase that runs on day delays while the prospect has not booked (slots 1-5).
--   * `post_booking`  - entered only when a booking is CONFIRMED (slots 6-7: the confirmation and the
--                       day-before note). The ladder is stopped at the same moment, so nothing can
--                       tell somebody to book the demo they just booked.
--   * `post_noshow`   - entered only when an operator records that the booked demo was NOT attended
--                       (slot 8: one re-book offer, never the ladder again).
--
-- Every column is additive and defaulted, so a campaign that does not use the new arms behaves
-- EXACTLY as before: its steps default to `ladder`, and its existing enrolments default to `ladder`.
--
-- `delay_anchor` decides what a step's `delay_days` is counted FROM. `previous` (the default) is the
-- historical rule: the delay is a gap after the previous send. `booking_start` counts from the booked
-- slot itself, which is the only way "the day before your call" can mean what it says when a prospect
-- books five days out instead of tomorrow.

-- 1. The step's phase.
ALTER TABLE email_campaign_steps
    ADD COLUMN IF NOT EXISTS phase text NOT NULL DEFAULT 'ladder';

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'email_campaign_steps_phase_check'
    ) THEN
        ALTER TABLE email_campaign_steps
            ADD CONSTRAINT email_campaign_steps_phase_check
            CHECK (phase IN ('ladder', 'post_booking', 'post_noshow'));
    END IF;
END $$;

-- 2. What the step's delay is counted from.
ALTER TABLE email_campaign_steps
    ADD COLUMN IF NOT EXISTS delay_anchor text NOT NULL DEFAULT 'previous';

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'email_campaign_steps_delay_anchor_check'
    ) THEN
        ALTER TABLE email_campaign_steps
            ADD CONSTRAINT email_campaign_steps_delay_anchor_check
            CHECK (delay_anchor IN ('previous', 'booking_start'));
    END IF;
END $$;

-- 3. The arm an enrolment is working through. `step_order` values are unique across the whole
--    campaign, so the runner walks the steps of its own phase in step_order order and a phase with
--    no further step finishes the enrolment (it never falls into another arm's steps).
ALTER TABLE email_campaign_enrollments
    ADD COLUMN IF NOT EXISTS phase text NOT NULL DEFAULT 'ladder';

-- 4. The booked slot, when the arm is counted from it (`delay_anchor = 'booking_start'`).
ALTER TABLE email_campaign_enrollments
    ADD COLUMN IF NOT EXISTS anchor_at timestamp with time zone;

-- 5. One enrolment per contact per campaign becomes one per contact per ARM. The ladder can finish,
--    the booking arm can start, and a later no-show can still enter its own arm without either
--    resurrecting the other. The old index would have refused the second arm outright.
DROP INDEX IF EXISTS email_campaign_enrollments_one_per_entity;
CREATE UNIQUE INDEX IF NOT EXISTS email_campaign_enrollments_one_per_entity
    ON email_campaign_enrollments (campaign_id, entity_type, entity_id, phase);
