-- 314_mailbox_signature_choice.sql — one address can send with its own Library signature
-- (kanban t_030e1845; David approved 2026-12-22 via Muse relay, bus seq 7716).
--
-- Inbox -> Mailboxes -> Edit offers four choices per address:
--   inherit  the workspace default signature (what every mailbox does today)
--   library  a NAMED signature from this workspace's Library, stored in signature_id
--   custom   the five fields below plus a P.S. and P.P.S. written for this address
--   off      no signature at all
--
-- `library` joins the signature_mode CHECK. The two postscript columns carry the per-address
-- P.S./P.P.S. for the `custom` choice (Library rows already have ps_text/pss_text, migrations
-- 270 and 313); an empty value prints nothing.
--
-- signature_id is a plain uuid with NO foreign key: the architecture standard (rule 6 / audit D2)
-- refuses an FK with no index that LEADS with the FK column, and a second index on this table would
-- itself fail the "every index leads tenant_id" rule. Every read joins through
-- email_signatures(id, tenant_id), so a deleted or foreign signature resolves to the workspace
-- default instead — the same behaviour ON DELETE SET NULL gave the campaign rung (migration 272).
--
-- Expand-only: every existing row keeps signature_mode='inherit', signature_id NULL and two NULL
-- postscript columns, so every mailbox renders byte-for-byte what it rendered before until a
-- choice is made on screen.

ALTER TABLE private_email_boxes ADD COLUMN IF NOT EXISTS signature_id uuid;
ALTER TABLE private_email_boxes ADD COLUMN IF NOT EXISTS signature_ps_text varchar(500);
ALTER TABLE private_email_boxes ADD COLUMN IF NOT EXISTS signature_pss_text varchar(500);

COMMENT ON COLUMN private_email_boxes.signature_id IS 'The Library signature this address sends with when signature_mode = library (NULL = workspace default). Read through email_signatures(id, tenant_id).';
COMMENT ON COLUMN private_email_boxes.signature_ps_text IS 'Per-address P.S. for signature_mode = custom; printed only when typed.';
COMMENT ON COLUMN private_email_boxes.signature_pss_text IS 'Per-address P.P.S. for signature_mode = custom; printed only when typed.';

ALTER TABLE private_email_boxes DROP CONSTRAINT IF EXISTS private_email_boxes_signature_mode_check;
ALTER TABLE private_email_boxes
    ADD CONSTRAINT private_email_boxes_signature_mode_check
    CHECK (signature_mode IN ('inherit', 'library', 'custom', 'off'));
