-- Migration 244: IMAP inbound retrieval per mailbox (kanban t_19c299dd)
--
-- WHY: inbound was WEBHOOK-ONLY (Mailgun / SendGrid). An account whose domain sits on an
-- ordinary SMTP mailbox could SEND from CoreSwift and never RECEIVE into it: the mail stayed in
-- the customer's own mailbox and the Shared Inbox stayed empty. This adds a second inbound
-- MODE for one mailbox: poll the customer's own IMAP INBOX and store each new message through
-- the SAME routing function the webhook uses (one writer, no second copy of the logic).
--
-- ⚠ CREDENTIAL COLUMN — `imap_secret_encrypted` ⚠
-- This column holds the mailbox password / app password, sealed with the app's own
-- AES-256-GCM secret_box (`private_email::encryption`, key SHA256(master ‖ ":" ‖ tenant_id) from
-- CORESWIFT_SECRET). It is NEVER plaintext, NEVER returned by any route (the box model skips it
-- and reports `imap_secret_configured` instead) and it must never be logged. A row written with
-- plaintext is a defect, not a shortcut.
--
-- POP3 is deliberately NOT part of this: every provider that offers POP3 offers IMAP, and POP3's
-- delete-on-fetch semantics fight an archive. No OAuth (Gmail/Microsoft) either — password /
-- app password IMAP only.

ALTER TABLE private_email_boxes
    ADD COLUMN IF NOT EXISTS inbound_mode text NOT NULL DEFAULT 'webhook',
    ADD COLUMN IF NOT EXISTS imap_host text,
    ADD COLUMN IF NOT EXISTS imap_port integer,
    ADD COLUMN IF NOT EXISTS imap_tls boolean NOT NULL DEFAULT true,
    ADD COLUMN IF NOT EXISTS imap_username text,
    ADD COLUMN IF NOT EXISTS imap_secret_encrypted text,
    ADD COLUMN IF NOT EXISTS imap_uidvalidity bigint,
    ADD COLUMN IF NOT EXISTS imap_last_uid bigint,
    ADD COLUMN IF NOT EXISTS imap_last_polled_at timestamptz,
    ADD COLUMN IF NOT EXISTS imap_last_error text;

-- A stored value no poller answers to is a dropdown entry that does nothing, so the mode is
-- constrained at the database, not only in the handler.
ALTER TABLE private_email_boxes
    DROP CONSTRAINT IF EXISTS private_email_boxes_inbound_mode_check;
ALTER TABLE private_email_boxes
    ADD CONSTRAINT private_email_boxes_inbound_mode_check
    CHECK (inbound_mode IN ('webhook', 'imap'));

-- The poller selects the boxes that are due. Partial, so the webhook-mode majority never enters
-- the index at all.
CREATE INDEX IF NOT EXISTS idx_private_email_boxes_imap_due
    ON private_email_boxes (imap_last_polled_at)
    WHERE inbound_mode = 'imap' AND status = 'active';

COMMENT ON COLUMN private_email_boxes.imap_secret_encrypted IS
    'CREDENTIAL (AES-256-GCM sealed, per-tenant key). Never plaintext, never returned by a route.';
COMMENT ON COLUMN private_email_boxes.imap_last_uid IS
    'Highest IMAP UID already ingested for this mailbox; advanced only after the message is stored.';
