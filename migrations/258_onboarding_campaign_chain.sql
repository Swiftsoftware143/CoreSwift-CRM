-- THE ONBOARDING CHAIN: tag -> per-product campaign -> calendar -> remind until booked -> stop on book
-- (David, 2026-12-04; kanban t_7ddbd0c4)
--
-- What already existed: the product prose tags (`CoreSwift Prospect`, …), the demo calendar
-- (`demo`), tag-triggered enrolment (`campaigns::enrol::enrol_for_tag`) and a runner that sends
-- due steps. What did not exist was the wiring BETWEEN them:
--
--   * a step had no human-facing TITLE/PURPOSE, so the console showed template slugs and the
--     operator could not see which email to write;
--   * nothing marked a campaign as a reminder ladder, so a confirmed booking could not retire the
--     chase that had just succeeded;
--   * nothing marked a campaign as the booking confirmation / no-show follow-up, so there was no
--     event-driven arm to enter once a booking was made.
--
-- Additive only: every new column is nullable or defaulted, so every existing campaign keeps
-- exactly the behaviour it had. A campaign with all three flags false is untouched by the new
-- hooks.

-- 1. The purpose line beside the internal title. `template_name` is the internal title shown in
--    the console; `purpose` says in one sentence what the email is FOR, which is what an operator
--    reads before writing the body. NULL on every step that existed before this migration.
ALTER TABLE email_campaign_steps
    ADD COLUMN IF NOT EXISTS purpose text;

-- 2. STOP ON BOOK. When a booking is confirmed for a contact, every ACTIVE enrolment of theirs in
--    a campaign carrying this flag is stopped with `stop_reason = 'booking_confirmed'`. This is
--    what makes "nobody gets book-a-demo five minutes after booking" true.
ALTER TABLE email_campaigns
    ADD COLUMN IF NOT EXISTS stop_on_booking boolean NOT NULL DEFAULT false;

-- 3. THE CONFIRMED SEQUENCE. A confirmed booking enrols the contact into every active campaign
--    carrying this flag, once (the same one-enrolment-per-contact-per-campaign rule every other
--    door obeys).
ALTER TABLE email_campaigns
    ADD COLUMN IF NOT EXISTS enrol_on_booking boolean NOT NULL DEFAULT false;

-- 4. THE NO-SHOW ARM. One follow-up offering a re-book, entered only when an operator records that
--    the booking was NOT attended. It never restarts the reminder ladder.
ALTER TABLE email_campaigns
    ADD COLUMN IF NOT EXISTS enrol_on_no_show boolean NOT NULL DEFAULT false;

-- 5. ATTENDANCE is an operator-recorded fact, not something inferred from a clock: the app cannot
--    know whether somebody turned up. NULL = not recorded yet (the honest default), 'attended' =
--    they came, 'no_show' = they did not. The no-show arm only fires on an explicit 'no_show'.
ALTER TABLE booking_bookings
    ADD COLUMN IF NOT EXISTS attendance text
        CHECK (attendance IN ('attended', 'no_show'));

COMMENT ON COLUMN email_campaign_steps.purpose IS
    'One-line purpose of this email, shown beside the internal title in the campaign console.';
COMMENT ON COLUMN email_campaigns.stop_on_booking IS
    'A confirmed booking stops this contact''s active enrolment in this campaign.';
COMMENT ON COLUMN email_campaigns.enrol_on_booking IS
    'A confirmed booking enrols the contact into this campaign (the confirmation sequence).';
COMMENT ON COLUMN email_campaigns.enrol_on_no_show IS
    'An operator recording a no-show enrols the contact into this campaign (the re-book arm).';
COMMENT ON COLUMN booking_bookings.attendance IS
    'Operator-recorded attendance: NULL unknown, attended, no_show.';
