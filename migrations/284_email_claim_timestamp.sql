-- 284_email_claim_timestamp.sql
--
-- The email lane had no way to tell a row that is being delivered from one whose delivery DIED.
--
-- `worker::deliver_queued_messages` claims a row with
--     UPDATE outbound_messages SET status = 'sending' WHERE id = $1 AND status = 'queued'
-- and then sends it in the same tick. Nothing ever moves a `sending` row again: if the process dies
-- mid-send (a deploy restart, an OOM kill, a cancelled future) the row is not `queued` (so no tick
-- looks at it), not `failed` (so the console's "Failed email sends" panel does not list it), and it
-- carries no reason. The message is silently lost while the panel tells the customer that "every
-- email this account sends is written down before the provider is called, so a refusal or an outage
-- cannot lose it".
--
-- The delivery_job outbox already reaps its stale `in_flight` rows; this column gives the email lane
-- the same arm. `claimed_at` is set AT CLAIM time, and the reaper treats
-- COALESCE(claimed_at, created_at) older than 30 minutes as dead, so a row stranded by the pre-284
-- binary (claimed_at NULL) is recovered too.
--
-- Why 30 minutes: a tick sends at most 10 messages and each provider call is bounded (15 s on the
-- HTTP providers, 10 s on the SMTP dial), so a LIVE tick finishes inside ~3 minutes. 30 minutes is a
-- ~10x margin against reaping a row that is still in flight.

ALTER TABLE outbound_messages ADD COLUMN IF NOT EXISTS claimed_at timestamp with time zone;

COMMENT ON COLUMN outbound_messages.claimed_at IS
  'When the email worker claimed this row (status=sending). NULL on a row queued but not yet claimed, and on rows written before migration 284; the reaper therefore ages by COALESCE(claimed_at, created_at) so a pre-284 stranded row is recovered too. A terminal state leaves the last claim time as history.';

-- The reap sweep is GLOBAL (it scans every workspace, exactly like the worker that owns it), so this
-- partial index cannot lead with tenant_id: it indexes only the handful of rows that are in flight at
-- any moment. Do NOT "correct" it into a tenant-leading shape — the per-tenant console read keeps its
-- own tenant-leading index. This is the same two-index rule the delivery_job outbox documents beside
-- its claim index and its console-read index.
CREATE INDEX IF NOT EXISTS idx_outbound_messages_in_flight
    ON outbound_messages (claimed_at)
    WHERE status = 'sending';
