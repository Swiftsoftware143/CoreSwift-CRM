-- People vs Automated, decided on the server at arrival (kanban item 2, 2027-01-01).
--
-- The inbox has had no way to tell a human correspondent from a machine that happened to write to
-- one of the account's addresses — a "your invoice is ready" notice and a reply from a customer
-- looked identical in the list. The signal already exists on most deliveries: the mail provider's
-- own headers (List-Unsubscribe, Precedence, Auto-Submitted, X-Auto-Response-Suppress) and a
-- no-reply/postmaster/bounce local part all say "a machine wrote this" before a human ever reads
-- the message. `providers::automated_classification` reads exactly that, ONCE, at the moment a
-- message is stored — never on the client, and never as a reason to send, route or notify
-- anything differently. It only labels what is already in the inbox.
--
-- `is_automated` is the flag the list/detail payloads and the People/Automated filter read.
-- `automated_reason` is a short, stable slug (`list-unsubscribe`, `precedence`, `auto-submitted`,
-- `auto-response-suppress`, `no-reply-address`) naming WHICH signal fired, for support and for a
-- reader who wants to know why a message was labelled that way. Both default false/NULL so every
-- row already in the table reads as "not classified yet" rather than a guess.
ALTER TABLE private_email_messages
    ADD COLUMN IF NOT EXISTS is_automated boolean NOT NULL DEFAULT false;

ALTER TABLE private_email_messages
    ADD COLUMN IF NOT EXISTS automated_reason varchar(40);

COMMENT ON COLUMN private_email_messages.is_automated IS
    'Set at inbound storage time from the provider''s own headers (List-Unsubscribe, Precedence, Auto-Submitted, X-Auto-Response-Suppress) or a no-reply/postmaster/bounce local part. Display-only: never changes sending, routing or notifications.';

COMMENT ON COLUMN private_email_messages.automated_reason IS
    'Which signal set is_automated (list-unsubscribe, precedence, auto-submitted, auto-response-suppress, no-reply-address). NULL when is_automated is false.';

-- The People/Automated filter reads this per account, newest first — the same shape as every
-- other folder/address filter on this table (architecture rule 5: tenant_id leads).
CREATE INDEX IF NOT EXISTS idx_private_email_messages_automated
    ON private_email_messages (tenant_id, is_automated, received_at DESC);
