-- 249_lead_tasks.sql — a hot lead becomes a JOB, not a number (kanban t_97689541)
--
-- The scoring engine has computed a score since CS-25 and NOTHING happened at the top of the range:
-- `scores.total_score` moved, `scores.category` flipped to 'hot', and the contact then sat there
-- until somebody happened to open the contact screen. The follow-up was a coincidence, not work.
--
-- This is the workspace's own task list. The `deal_tasks` table beside it is DEAL-scoped (its
-- `opportunity_id` is NOT NULL and it is only reachable from one deal card), so it cannot hold a
-- workspace-level follow-up, and a hot lead usually has no deal yet.
--
-- IDEMPOTENCY IS THE DATABASE'S JOB, not the caller's. `source_key` is a partial UNIQUE index, so a
-- replayed score event (a Mailgun `opened` delivered twice, a retried webhook, the same event fed
-- through two doors) cannot create a second task. The key carries the CROSSING NUMBER, so a lead
-- that goes hot, is worked and goes hot AGAIN gets a fresh task, while a replay inside the same
-- crossing writes nothing.
--
-- The generation settings live on the workspace row, not here:
--   tenants.settings -> 'lead_tasks' -> {"enabled": bool, "threshold": 1..100, "due_in_days": 0..30}
-- Absent keys fall back to enabled=true, threshold=70 (the engine's own hot floor,
-- src/scoring/models.rs::QUALIFIED_MAX + 1), due_in_days=1. See src/tasks/settings.rs.

CREATE TABLE IF NOT EXISTS tasks (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id        uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    title            text NOT NULL,
    notes            text,
    due_date         date,
    -- 'open' | 'done'. A task is DONE or it is not; there is no third state to reconcile.
    status           text NOT NULL DEFAULT 'open',
    priority         text NOT NULL DEFAULT 'normal',
    -- Both optional: a generated hot-lead task links the contact (and the deal, when one exists);
    -- a manual task may link neither.
    contact_id       uuid REFERENCES contacts(id) ON DELETE CASCADE,
    opportunity_id   uuid REFERENCES opportunities(id) ON DELETE CASCADE,
    assigned_to      uuid REFERENCES users(id) ON DELETE SET NULL,
    -- 'manual' (a person typed it) | 'score_threshold' (the scoring engine generated it).
    source           text NOT NULL DEFAULT 'manual',
    -- NULL for manual rows; the unique key for a generated row (see the index below).
    source_key       text,
    -- WHAT RAISED IT: the score that crossed the bar and the band it landed in. Kept as columns and
    -- not only in `notes` so a report can ask "which tasks came from scoring, at what score".
    trigger_score    integer,
    trigger_category text,
    completed_at     timestamptz,
    created_by       uuid REFERENCES users(id) ON DELETE SET NULL,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT tasks_status_check CHECK (status IN ('open', 'done')),
    CONSTRAINT tasks_source_check CHECK (source IN ('manual', 'score_threshold')),
    -- The two columns cannot disagree: a row that says 'done' carries the stamp, and clearing the
    -- stamp re-opens it. This is what stops a console toggle from leaving a task "done" with no
    -- completion time and a stale `status` after a partial update.
    CONSTRAINT tasks_done_stamp CHECK ((status = 'done') = (completed_at IS NOT NULL))
);

-- One generated task per (workspace, crossing). Replays collide; a new crossing does not.
CREATE UNIQUE INDEX IF NOT EXISTS tasks_source_key_once
    ON tasks (tenant_id, source_key)
    WHERE source_key IS NOT NULL;

-- The console's list is "this workspace's open tasks, soonest due first".
CREATE INDEX IF NOT EXISTS idx_tasks_tenant_status_due
    ON tasks (tenant_id, status, due_date);

-- The contact screen asks "what does this lead owe us".
CREATE INDEX IF NOT EXISTS idx_tasks_tenant_contact
    ON tasks (tenant_id, contact_id, created_at DESC);

COMMENT ON TABLE tasks IS
    'Workspace task list. source=score_threshold rows are generated when a contact crosses the hot-lead bar; source_key makes the generation idempotent across replayed events.';
COMMENT ON COLUMN tasks.source_key IS
    'Generation key: ''score_hot:<contact_id>:<crossing number>''. Partial UNIQUE (tenant_id, source_key).';
