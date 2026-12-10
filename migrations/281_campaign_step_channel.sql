-- 281_campaign_step_channel.sql — a campaign step can be sent as a text message.
--
-- Until now every campaign step was an email: `email_campaign_steps` had a subject and a body and
-- the runner always took the email lane. The delivery layer already carries `sms` (Telnyx) through
-- the same `providers::deliver` / `outbound_messages` path as email, so the only missing piece was
-- a per-step channel. Additive and defaulted: EVERY step that exists keeps `email` and behaves
-- byte-for-byte as it did, so nothing changes for a campaign nobody edits.
--
-- `sms` steps use `body` as the text (the subject is ignored), and the runner sends them to the
-- contact's phone number through the existing Telnyx arm — including the fiction-number refusal
-- that already guards that transport. A contact with no phone is stopped with a plain-English
-- reason on the enrolment rather than silently skipped.

ALTER TABLE email_campaign_steps
    ADD COLUMN IF NOT EXISTS channel text NOT NULL DEFAULT 'email';

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint WHERE conname = 'email_campaign_steps_channel_check'
    ) THEN
        ALTER TABLE email_campaign_steps
            ADD CONSTRAINT email_campaign_steps_channel_check
            CHECK (channel IN ('email', 'sms'));
    END IF;
END $$;

COMMENT ON COLUMN email_campaign_steps.channel IS
    'How this step is delivered: email (default, every pre-existing step) or sms. An sms step sends body as the text to the contact phone.';
