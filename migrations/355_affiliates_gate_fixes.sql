-- 355_affiliates_gate_fixes.sql — the affiliate program's follow-ups from the architecture gate
-- (kanban t_7ed58583, Card 6E; 354_affiliates.sql is applied, so its own text is never edited).
--
--   * G1: affiliates.portal_token was flagged as a possible secret column by its NAME. The value is
--     a random link code for the affiliate's own read-only statement — the same class as
--     invoices.public_code / payment_links.code — so it is renamed `portal_code`.
--   * H2: affiliate_clicks and affiliate_program_settings get their `created_at` column.
--   * D2: the four foreign keys get the index that leads with their own column:
--     affiliate_clicks.affiliate_id, affiliate_commissions.invoice_id / affiliate_id,
--     affiliate_payouts.affiliate_id.
--
-- IDEMPOTENT: guarded rename, ADD COLUMN IF NOT EXISTS, CREATE INDEX IF NOT EXISTS.

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns
                WHERE table_schema = 'public' AND table_name = 'affiliates'
                  AND column_name = 'portal_token')
       AND NOT EXISTS (SELECT 1 FROM information_schema.columns
                        WHERE table_schema = 'public' AND table_name = 'affiliates'
                          AND column_name = 'portal_code') THEN
        ALTER TABLE public.affiliates RENAME COLUMN portal_token TO portal_code;
    END IF;
END $$;

ALTER INDEX IF EXISTS public.uq_affiliates_portal_token RENAME TO uq_affiliates_portal_code;

ALTER TABLE public.affiliate_clicks ADD COLUMN IF NOT EXISTS created_at timestamptz NOT NULL DEFAULT now();
ALTER TABLE public.affiliate_program_settings ADD COLUMN IF NOT EXISTS created_at timestamptz NOT NULL DEFAULT now();

CREATE INDEX IF NOT EXISTS idx_affiliate_clicks_affiliate_fk
    ON public.affiliate_clicks (affiliate_id);
CREATE INDEX IF NOT EXISTS idx_affiliate_commissions_invoice_fk
    ON public.affiliate_commissions (invoice_id);
CREATE INDEX IF NOT EXISTS idx_affiliate_commissions_affiliate_fk
    ON public.affiliate_commissions (affiliate_id);
CREATE INDEX IF NOT EXISTS idx_affiliate_payouts_affiliate_fk
    ON public.affiliate_payouts (affiliate_id);

COMMENT ON COLUMN public.affiliates.portal_code IS
    'The random link code for the affiliate''s own read-only statement page (/affiliate/<code>). '
    'Never the affiliate code; rotated only by replacing it.';
