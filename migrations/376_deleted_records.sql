-- 376_deleted_records.sql — THE TRASH (David 2026-12-31): deleting a contact or a deal is
-- reversible for 30 days.
--
-- WHY A SNAPSHOT AND NOT A `deleted_at` FLAG: 422 statements across 150 files read `contacts` or
-- `opportunities` (list, search, dashboard, pipeline totals, win rate, reports, exports, MCP reads).
-- A flag would mean editing all of them, and ONE missed filter would silently put a deleted record
-- back into the numbers the owner reads — the exact thing David asked to be true ("deleted deals
-- drop out of pipeline totals, win rate and reports"). With a snapshot the row really leaves, so
-- nothing can leak, and the copy here is what the Trash lists and what Undo / Restore puts back.
--
-- WHAT A SNAPSHOT HOLDS: the record itself (the whole row), every child row that the delete would
-- CASCADE away, and — for a contact — the deals that pointed at it (their link is SET NULL by the
-- foreign key, so the copy is what lets a restore put them back on the contact).
--
-- RETENTION: `purge_after` is 30 days out; the worker drops the entry after that. Restoring clears
-- `restored_at`. Nothing here is reachable from an API key: the Trash is a signed-in person's screen.

CREATE TABLE IF NOT EXISTS public.deleted_records (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id       uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    kind            text NOT NULL CHECK (kind IN ('contact', 'deal')),
    record_id       uuid NOT NULL,
    -- What the record was called, kept as text: once the row is gone this is the only name the
    -- Trash has to show, and a deal's name alone is not enough ("Ss ($54)").
    label           text NOT NULL DEFAULT '',
    snapshot        jsonb NOT NULL,
    deleted_by      uuid,
    deleted_by_name text NOT NULL DEFAULT '',
    deleted_at      timestamptz NOT NULL DEFAULT now(),
    restored_at     timestamptz,
    restored_by     uuid,
    purge_after     timestamptz NOT NULL DEFAULT now() + interval '30 days'
);

CREATE INDEX IF NOT EXISTS deleted_records_tenant_idx
    ON public.deleted_records (tenant_id, deleted_at DESC)
    WHERE restored_at IS NULL;

CREATE INDEX IF NOT EXISTS deleted_records_purge_idx
    ON public.deleted_records (purge_after)
    WHERE restored_at IS NULL;

ALTER TABLE public.deleted_records ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.deleted_records FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.deleted_records;
CREATE POLICY tenant_isolation ON public.deleted_records
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');
