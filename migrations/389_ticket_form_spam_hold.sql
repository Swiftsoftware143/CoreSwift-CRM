-- 389 · a spam-scored public form submission is HELD, never dropped (kanban t_471d05c8)
--
-- The two public form doors (POST /api/public/contact, POST /api/s/:tenant_id/ticket) write a ticket
-- straight into the workspace queue and notify every seat. A bot that clears the honeypot, the
-- submit timer and the per-IP limit would otherwise flood the queue and the bell.
--
-- A message that scores as spam is still STORED — a real lead must never be lost — but it is flagged
-- so it stays out of the notification fan-out, out of routing (routed_at is stamped on insert for a
-- held row so the routing worker's `routed_at IS NULL` work list never picks it up) and out of the
-- contact-opened milestone check. A person can still open the row and release it.
--
-- Guarded with IF NOT EXISTS so a re-run on an install that already has the columns is a no-op.

ALTER TABLE tickets ADD COLUMN IF NOT EXISTS spam_held boolean NOT NULL DEFAULT false;
ALTER TABLE tickets ADD COLUMN IF NOT EXISTS spam_reason text;

COMMENT ON COLUMN tickets.spam_held IS
  'True when the public form spam scorer held this ticket: stored, not notified, not routed (kanban t_471d05c8).';
COMMENT ON COLUMN tickets.spam_reason IS
  'Comma-separated scorer reasons for a held ticket: many_links, throwaway_email, repeated_text.';

CREATE INDEX IF NOT EXISTS idx_tickets_spam_held
  ON tickets (tenant_id, created_at DESC)
  WHERE spam_held;
