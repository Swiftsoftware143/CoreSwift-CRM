-- 349_win_back_entries.sql — the win-back entry ledger (kanban t_8b82d1c2, Card 9).
--
-- ONE ROW PER PERSON PER ENTRY into a win-back automation (a NORMAL automation_rules row whose
-- trigger_config carries "winback": true). The ledger does two jobs:
--   * the 180-DAY RE-ENTRY RULE: a person may enter the SAME win-back only when their last entry
--     for that rule is more than 180 days old (checked under an advisory lock, so two scan passes
--     cannot enter the same person twice);
--   * the REPORT: people entered, replied, booked, bought and revenue are all measured FROM the
--     entered_at instant of this row against the live records (replies, bookings, purchases, won
--     deals and paid invoices — the same money the revenue report counts).
--
-- Everything here is additive. Undo: DROP TABLE public.win_back_entries; DELETE FROM
-- _sqlx_migrations WHERE version = 349; — or restore the pre-change backup.
CREATE TABLE IF NOT EXISTS public.win_back_entries (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    rule_id     uuid NOT NULL REFERENCES public.automation_rules(id) ON DELETE CASCADE,
    contact_id  uuid NOT NULL REFERENCES public.contacts(id) ON DELETE CASCADE,
    entered_via text NOT NULL DEFAULT 'scan',
    entered_at  timestamptz NOT NULL DEFAULT now(),
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS win_back_entries_tenant_rule_idx
    ON public.win_back_entries (tenant_id, rule_id, entered_at DESC);
CREATE INDEX IF NOT EXISTS win_back_entries_rule_contact_idx
    ON public.win_back_entries (rule_id, contact_id, entered_at DESC);
CREATE INDEX IF NOT EXISTS win_back_entries_contact_idx
    ON public.win_back_entries (contact_id, entered_at DESC);

ALTER TABLE public.win_back_entries ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.win_back_entries FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON public.win_back_entries;
CREATE POLICY tenant_isolation ON public.win_back_entries
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.win_back_entries IS
    'Win-back entry ledger (Card 9): one row per person entered into a win-back automation. Enforces re-entry at most once every 180 days per rule and is the anchor the win-back report measures replies, bookings, purchases and revenue from. Tenant table under tenant_isolation.';
