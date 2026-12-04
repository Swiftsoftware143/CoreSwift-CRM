-- 257 — ticket numbering for a ticket that has NO workspace.
--
-- MEASURED ON LIVE 2026-12-04: POST /api/public/plan-request and POST /api/public/support-request
-- both answered 500 "Database error". The app log carried the cause verbatim:
--
--   insert or update on table "helpdesk_ticket_counters" violates foreign key constraint
--   "helpdesk_ticket_counters_tenant_id_fkey"
--
-- The public doors file a ticket with `tenant_id IS NULL` (no workspace, no credential — a visitor
-- asking for the $1 Inbox plan, or a customer locked out of their account mailing the contact page).
-- The numbering trigger from 162 has always numbered such a ticket against the sentinel
-- 00000000-0000-0000-0000-000000000000, and 256 added a FOREIGN KEY from
-- helpdesk_ticket_counters.tenant_id to tenants(id) — so the sentinel row is impossible and EVERY
-- anonymous ticket insert fails. The contact form is the only door a locked-out customer has, and
-- the Inbox plan's "Ask for it" form is the only way to ask for that plan: both were dead at the
-- last step, after the visitor had typed everything.
--
-- FIX: a no-workspace ticket is numbered within the no-workspace scope the unique index
-- idx_tickets_tenant_number already uses (COALESCE(tenant_id, sentinel), number) — it never needs a
-- counter row, so the foreign key stays exactly as it is and stays meaningful. The advisory lock
-- serialises two simultaneous anonymous submissions (rare: a public form), so they cannot read the
-- same MAX and collide on that unique index.
CREATE OR REPLACE FUNCTION helpdesk_assign_ticket_number() RETURNS trigger AS $$
BEGIN
    IF NEW.number IS NULL THEN
        IF NEW.tenant_id IS NULL THEN
            -- No workspace: number it against the no-workspace scope itself.
            PERFORM pg_advisory_xact_lock(hashtext('tickets_anonymous_number'));
            SELECT COALESCE(MAX(number), 0) + 1 INTO NEW.number
              FROM tickets WHERE tenant_id IS NULL;
        ELSE
            -- A workspace ticket keeps the per-account counter (and its row lock) from 162.
            INSERT INTO helpdesk_ticket_counters (tenant_id, next_number)
            VALUES (NEW.tenant_id, 2)
            ON CONFLICT (tenant_id) DO UPDATE
               SET next_number = helpdesk_ticket_counters.next_number + 1
            RETURNING next_number - 1 INTO NEW.number;
        END IF;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;
