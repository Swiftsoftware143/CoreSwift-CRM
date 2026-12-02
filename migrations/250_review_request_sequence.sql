-- 250_review_request_sequence.sql — a WON deal asks the customer for a review (kanban t_a43781bc)
--
-- The sequence engine already existed: campaigns, steps with delays, a runner that sends, reply->
-- stop and per-campaign opt-outs (Flawless Follow-Up). What was missing is the TRIGGER that matters
-- after a sale: nothing turned "this deal is won" into "ask this person how we did". An operator had
-- to remember to enrol the contact by hand, so the ask happened for the deals somebody thought of.
--
-- Two additive columns on the campaign, both defaulted so every existing row keeps today's behaviour
-- byte for byte:
--
--   enrol_on_deal_won — the campaign ENROLS the deal's contact the moment the deal flips to won.
--     Off by default: an existing campaign must not start mailing people because a migration ran.
--     Enrolment still goes through the ONE writer (campaigns::enrol::enrol_into_campaign), so the
--     opt-out, the account-wide suppression list, the active-status rule, the one-row-per-contact
--     rule and the "a contact with no mailbox is refused" rule all apply unchanged.
--
--   review_url — where the review is actually left (a Google/Trustpilot/industry-page address the
--     workspace owns). Bound as {{review_link}} when the message is rendered, so the reminder cannot
--     drift from the ask, and a message is refused at build time when the address is missing rather
--     than shipping a button that goes nowhere.

ALTER TABLE email_campaigns ADD COLUMN IF NOT EXISTS enrol_on_deal_won boolean NOT NULL DEFAULT false;
ALTER TABLE email_campaigns ADD COLUMN IF NOT EXISTS review_url text;
