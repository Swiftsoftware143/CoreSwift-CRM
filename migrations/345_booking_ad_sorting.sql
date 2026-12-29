-- 345: Ads arriving by email + approval both ways (kanban t_1064fdee, Card 19).
--
-- A sponsor replies to the instruction email with their artwork. This holds:
--   * the calendar's own inbound key, so the reply address for a calendar is stable and is not
--     wiped when the owner saves the After-booking form (that form replaces settings.ad_mail whole);
--   * the outbound message the instructions went out as, so a reply can be matched BY THREAD
--     (outbound_messages.message_id carries the provider's Message-Id once it is sent);
--   * booking_ad_replies — every email that arrived: which booking it was matched to and HOW
--     (thread -> booking number -> sender), or 'needs_sorting' when nothing matched. Never guessed;
--   * booking_ad_files.source ('upload' | 'email' | 'design') and reply_id/order_id-nullable so a
--     file that arrived on an unsorted email waits in the tray until a person says which booking.
--
-- Additive and reversible: DROP TABLE booking_ad_replies; ALTER TABLE booking_ad_files DROP COLUMN
-- source, message_id, reply_id; ALTER TABLE booking_orders DROP COLUMN ad_mail_outbound_id;
-- ALTER TABLE booking_calendars DROP COLUMN ad_inbound_key; DELETE FROM _sqlx_migrations WHERE
-- version = 345.
ALTER TABLE booking_calendars ADD COLUMN IF NOT EXISTS ad_inbound_key text;
CREATE UNIQUE INDEX IF NOT EXISTS uq_booking_calendars_ad_inbound_key
    ON booking_calendars (ad_inbound_key) WHERE ad_inbound_key IS NOT NULL;

ALTER TABLE booking_orders ADD COLUMN IF NOT EXISTS ad_mail_outbound_id uuid;

ALTER TABLE booking_ad_files ADD COLUMN IF NOT EXISTS source text NOT NULL DEFAULT 'upload';
ALTER TABLE booking_ad_files ADD COLUMN IF NOT EXISTS message_id text;
ALTER TABLE booking_ad_files ADD COLUMN IF NOT EXISTS reply_id uuid;
ALTER TABLE booking_ad_files ALTER COLUMN order_id DROP NOT NULL;
CREATE INDEX IF NOT EXISTS booking_ad_files_reply_idx ON booking_ad_files (reply_id);

CREATE TABLE IF NOT EXISTS booking_ad_replies (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id     uuid NOT NULL,
    calendar_id   uuid NOT NULL,
    order_id      uuid,
    from_email    text NOT NULL,
    subject       text NOT NULL DEFAULT '',
    body          text NOT NULL DEFAULT '',
    message_id    text,
    in_reply_to   text,
    references_hdr text,
    match_method  text NOT NULL DEFAULT 'none',
    status        text NOT NULL DEFAULT 'needs_sorting',
    received_at   timestamptz NOT NULL DEFAULT now(),
    matched_at    timestamptz,
    matched_by    text
);
CREATE UNIQUE INDEX IF NOT EXISTS uq_booking_ad_replies_msg
    ON booking_ad_replies (tenant_id, message_id) WHERE message_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS booking_ad_replies_status_idx
    ON booking_ad_replies (tenant_id, status);
CREATE INDEX IF NOT EXISTS booking_ad_replies_cal_idx
    ON booking_ad_replies (calendar_id, status);
