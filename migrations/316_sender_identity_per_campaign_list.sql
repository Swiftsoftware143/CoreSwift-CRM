-- 316_sender_identity_per_campaign_list.sql — a campaign or a list can send as its OWN From identity
-- (kanban t_198daf74; David's sender ruling 2026-12-22, bus seq 7658).
--
--   newsletters            From name "David Giraudy, Publisher, <Newsletter Name>", from david@<domain>
--   directory / business   "David Giraudy, Founder, ZaarHub" / "... Founder / Account Manager, ZaarHub",
--                          from david@zaarhub.com
--
-- Until now the From identity was ONE per workspace: `load_delivery_config` (settings -> earliest
-- verified private_email_domains row -> platform) and `load_automation_delivery_config`
-- (noreply@mg.<main domain>). There was no column on email_campaigns, lists or outbound_messages to
-- carry a per-campaign / per-list choice, so every audience of one workspace mailed as the same
-- identity and one "Publisher" signature could not name each city's publication.
--
--   email_campaigns.from_address / from_name  the campaign's own sender (campaign detail card)
--   lists.from_address / from_name            the list's own sender default (used by a broadcast)
--   outbound_messages.from_address / from_name the SNAPSHOT the mailer reads at send time, written when
--                                             the row is queued, so a later edit of the campaign or the
--                                             list never rewrites a message already in the queue.
--
-- NULL everywhere = the workspace identity, byte-for-byte the behaviour every existing row already
-- has. No index is added: every read is by primary key (or through the tenant-scoped row already
-- being loaded), and the architecture standard refuses a second index that does not lead tenant_id.
-- Expand-only, no default, no backfill.

ALTER TABLE email_campaigns ADD COLUMN IF NOT EXISTS from_address text;
ALTER TABLE email_campaigns ADD COLUMN IF NOT EXISTS from_name text;
ALTER TABLE lists ADD COLUMN IF NOT EXISTS from_address text;
ALTER TABLE lists ADD COLUMN IF NOT EXISTS from_name text;
ALTER TABLE outbound_messages ADD COLUMN IF NOT EXISTS from_address text;
ALTER TABLE outbound_messages ADD COLUMN IF NOT EXISTS from_name text;

COMMENT ON COLUMN email_campaigns.from_address IS 'The From address this sequence sends as (NULL = the workspace identity). Must sit on a verified sending domain of the workspace, or be one of its active mailboxes.'; 
COMMENT ON COLUMN email_campaigns.from_name IS 'The From display name this sequence sends as (NULL = the workspace/branding name).';
COMMENT ON COLUMN lists.from_address IS 'The From address a broadcast to this list sends as when the request names none (NULL = the workspace identity).';
COMMENT ON COLUMN lists.from_name IS 'The From display name a broadcast to this list sends as when the request names none.';
COMMENT ON COLUMN outbound_messages.from_address IS 'Snapshot of the From address chosen when this message was queued (NULL = the workspace identity). Read by the mailer at send time.';
COMMENT ON COLUMN outbound_messages.from_name IS 'Snapshot of the From display name chosen when this message was queued (NULL = the workspace/branding name).';
