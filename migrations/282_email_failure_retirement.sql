-- 282_email_failure_retirement.sql
--
-- The email lane's historical failures, classified and retired (kanban t_c4fe7851).
--
-- Measured 2026-12-10 on the live store: 132 rows sat at status='failed', and every one of them
-- carried a stored reason (the console already renders it). What none of them could do was be
-- retried. This migration deals with the part of the CEO's scoped approval that is DATA, not code:
-- the historical test artefacts stop being counted as provider failures.
--
-- The classification, by stored reason:
--   119  "permanent: destination '<addr>' cannot exist: '<domain>' is a name reserved by RFC 2606 /
--         RFC 6761 ..."  — reserved test names (@example.invalid and friends). No provider was ever
--         asked, and no provider ever can deliver there.
--     2  "permanent: suppressed for this account (...)"  — test accounts on our own sending domain.
--     7  "permanent: Sending is paused for this deployment (EMAIL_SENDING_PAUSED) ..."  — REAL
--         addresses; the message was refused by our own pause, not by a provider. KEPT `failed` so
--         it stays visible WITH its reason and can be re-queued deliberately.
--     2  "Mailgun domain not configured"  — real addresses; the account's domain was not set up.
--         KEPT.
--     1  "permanent: Mailgun returned 400 ..."  — malformed address; provider refused. KEPT.
--     1  "permanent: Mailgun returned 401 ..."  — provider credential refused for that domain. KEPT.
--
-- Why `suppressed` and not DELETE: that is exactly the status this app already gives such a send
-- (communications::providers::record_attempt stores `suppressed` when the destination cannot
-- receive the message — no provider asked, so `failed` would blame a carrier that was never
-- contacted). The record of what was tried survives, the failure count stops lying, and the console's
-- re-queue door refuses these rows BY NAME instead of offering a press that can only fail again.
--
-- Idempotent: it only matches rows still carrying the old failure text and still `failed`.

UPDATE outbound_messages
   SET status = 'suppressed',
       error_message = 'suppressed: ' || regexp_replace(error_message, '^permanent:\s*', ''),
       scheduled_at = NULL
 WHERE status = 'failed'
   AND (error_message ILIKE '%cannot exist:%reserved%'
        OR error_message ILIKE '%suppressed for this account%');
