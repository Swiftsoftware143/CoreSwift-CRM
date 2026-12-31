-- 380_contacts_phone_lookup_index.sql
-- THE CALL-SCREENING LOOKUP INDEX (David 2026-12-31).
--
-- Spam Shield (Missed Call Respondr) asks CoreSwift one question while a call is RINGING: is this
-- number already a contact or a lead in this workspace? A sequential scan over a workspace's
-- contacts would be answerable but wrong — the answer has to come back in well under the time a
-- phone rings — so the comparison is indexed.
--
-- The number is compared on its LAST 10 DIGITS, because +1 720 555 0142, (720) 555-0142 and
-- 720.555.0142 are the same person and stored phones are whatever the person typed. The expression
-- below is the EXACT one the handler queries; if the two ever drift the index stops being used and
-- only the speed is lost, never the answer (see src/contacts/lookup.rs).

CREATE INDEX IF NOT EXISTS idx_contacts_phone_last10
    ON contacts (tenant_id, (right(regexp_replace(phone, '[^0-9]', '', 'g'), 10)))
    WHERE phone IS NOT NULL;

COMMENT ON INDEX idx_contacts_phone_last10 IS
  'Last-10-digit phone match per workspace — the Spam Shield contact lookup (src/contacts/lookup.rs).';
