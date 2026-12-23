-- 313_signature_pss.sql — the SECOND postscript (P.P.S.) on a signature
--
-- David, 2026-12-22 (kanban t_e067f588): a signature carries a P.S. (the call to action) AND a
-- P.P.S. (a second, softer nudge), so neither has to be typed into each email. The library already
-- had `ps_text` (migration 270); this adds the matching second line, `pss_text`, written by the
-- same signature endpoints and rendered under the P.S. with merge tokens filled per recipient.
--
-- Expand-only and safe on live: every existing row gets an empty string, which renders nothing —
-- the signature output is byte-for-byte unchanged until someone fills the field in.
ALTER TABLE email_signatures ADD COLUMN IF NOT EXISTS pss_text text NOT NULL DEFAULT '';

COMMENT ON COLUMN email_signatures.pss_text IS 'Optional second postscript line, printed as P.P.S. under the P.S. Merge tokens are rendered at send time; empty prints nothing.';
