-- 361_bids.sql — GOVERNMENT BID TRACKER (kanban t_60eb93ed, Card 17)
--
-- WHAT THE BOX HAD AFTER 360 (measured): a "Bid Opportunities" CONTACT LIST (its welcome email and
-- text rules already drafted) and NOTHING ELSE. There was no bid record, no due date, no questions
-- deadline, no status, no reminder and no screen. A government deadline lived in an inbox.
--
-- WHAT THIS ADDS (all additive; idempotent; safe to re-run):
--   1. `bids` — ONE record per opportunity: title, agency, solicitation number, link, the business
--      that bids, the questions deadline, the due date AND time (a timestamptz plus the zone the
--      operator entered it in, so the wall-clock time is never guessed), status
--      (reviewing | bidding | submitted | won | lost | no_bid), notes, files (tracked links) and
--      the CONTACT connected to the bid (the agency person — never messaged automatically).
--   2. `bid_tasks` — the schedule of the owner's own reminder TASKS, one row per
--      (bid, kind, days_before, deadline date). The task itself is a row in `tasks`
--      (source = 'automation', source_key = bid:<bid>:<kind>:<days_before>:<date>) so it shows in
--      the existing task list, and this table is the record of what was scheduled and what was
--      cleared and why.
--
-- Nothing is deleted here. No existing row is rewritten. `tasks_source_check` already accepts
-- 'automation' (migration 253), which is the source every machine-written task uses.

-- 1. THE BID RECORD ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.bids (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id           uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    title               text NOT NULL,
    agency              text NOT NULL DEFAULT '',
    solicitation_number text NOT NULL DEFAULT '',
    link                text NOT NULL DEFAULT '',
    bidding_business    text NOT NULL DEFAULT '',
    -- Both deadlines are instants (a deadline is a moment in the AGENCY's day). `deadline_tz` is
    -- the zone the operator typed it in: the wall clock shown and the DAY the reminder task lands
    -- on are both computed in that zone, never in the server's.
    question_deadline   timestamptz,
    due_at              timestamptz,
    deadline_tz         text NOT NULL DEFAULT 'America/New_York',
    status              text NOT NULL DEFAULT 'reviewing',
    notes               text NOT NULL DEFAULT '',
    -- Tracked documents: [{"name": "...", "url": "...", "added_at": "..."}]. References, not blobs.
    files               jsonb NOT NULL DEFAULT '[]'::jsonb,
    -- The agency person this bid is about. A contact connected to a bid NEVER receives an
    -- automated email or text (enforced at every automated send door; see src/bids/service.rs).
    contact_id          uuid REFERENCES contacts(id) ON DELETE SET NULL,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT bids_status_check
        CHECK (status IN ('reviewing', 'bidding', 'submitted', 'won', 'lost', 'no_bid'))
);

CREATE INDEX IF NOT EXISTS bids_tenant_due_idx
    ON public.bids (tenant_id, due_at);
CREATE INDEX IF NOT EXISTS bids_tenant_status_idx
    ON public.bids (tenant_id, status);
CREATE INDEX IF NOT EXISTS bids_tenant_contact_idx
    ON public.bids (tenant_id, contact_id)
    WHERE contact_id IS NOT NULL;

ALTER TABLE public.bids ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.bids FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.bids;
CREATE POLICY tenant_isolation ON public.bids
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.bids IS
    'One government bid opportunity: title, agency, solicitation number, link, bidding business, questions deadline, due date+time (timestamptz + deadline_tz), status reviewing|bidding|submitted|won|lost|no_bid, notes, tracked files, and the agency contact (never messaged automatically). Tenant table under tenant_isolation.';

-- 2. THE REMINDER TASK SCHEDULE --------------------------------------------------------------

CREATE TABLE IF NOT EXISTS public.bid_tasks (
    id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id      uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    bid_id         uuid NOT NULL REFERENCES public.bids(id) ON DELETE CASCADE,
    -- due = before the due date, question = before the questions deadline.
    kind           text NOT NULL CHECK (kind IN ('due', 'question')),
    -- The offset the task was scheduled at. 0 is the task created RIGHT AWAY when the bid was
    -- added late (the dates it would have had have already passed).
    days_before    integer NOT NULL CHECK (days_before >= 0),
    -- The DEADLINE DATE (in the bid's own zone) this row belongs to: moving a deadline moves the
    -- rows, because the new deadline is a new anchor.
    anchor_date    date NOT NULL,
    due_date       date NOT NULL,
    status         text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'cleared')),
    task_id        uuid REFERENCES tasks(id) ON DELETE SET NULL,
    cleared_reason text,
    created_at     timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    UNIQUE (bid_id, kind, days_before, anchor_date)
);

CREATE INDEX IF NOT EXISTS bid_tasks_bid_idx
    ON public.bid_tasks (tenant_id, bid_id, status);
CREATE INDEX IF NOT EXISTS bid_tasks_task_idx
    ON public.bid_tasks (task_id)
    WHERE task_id IS NOT NULL;

ALTER TABLE public.bid_tasks ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.bid_tasks FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.bid_tasks;
CREATE POLICY tenant_isolation ON public.bid_tasks
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                OR current_setting('app.service', true) = 'on');

COMMENT ON TABLE public.bid_tasks IS
    'The schedule of the owner tasks for a bid (14/7/2 days before the due date, 2 days before the questions deadline by default; days are settings on tenants.settings->bid_reminders). One row per (bid, kind, days_before, deadline date); the task itself is a row in tasks with source automation. A cleared row keeps its reason. Tenant table under tenant_isolation.';
