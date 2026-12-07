-- Phase 0 chassis, piece 1 of 5: the delivery-job outbox (ARCHITECTURE.md v1 decision 3, section 2(b)).
--
-- WHY THIS EXISTS: nothing in this app had a durable record of work that leaves the process. Mail and
-- webhooks were fire-and-forget with per-sender retry logic, so a provider hiccup lost the message, a
-- crash mid-send lost it silently, and nothing could answer "what did we fail to deliver". The standard
-- replaces that with one table: every outbound attempt is a row, retried on a fixed ladder, and after the
-- last attempt it becomes `dead` where a human can see it. Nothing dropped, nothing retried forever.
--
-- The shape is copied from the standard rather than invented (decision: copy, don't reinvent), including
-- the idempotency key and the claim/reap contract.
--
-- ONE DELIBERATE DIVERGENCE, recorded rather than silently "fixed": the standard's own claim index leads
-- with `run_after`, which contradicts its hard rule "every index leads with tenant_id". Both are wanted —
-- the claim must be cheap and global, while the console reads one tenant's dead letters — so this file
-- carries BOTH: the standard's claim index exactly as written, plus a tenant-leading index for the
-- per-tenant reads. A future reader should not "correct" either one without reading this comment.

CREATE TABLE IF NOT EXISTS delivery_job (
    id               uuid PRIMARY KEY,
    tenant_id        uuid NOT NULL,
    event_id         uuid NOT NULL,                    -- envelope idempotency key
    job_type         text NOT NULL,
    destination      text NOT NULL,
    payload          jsonb NOT NULL,                   -- no secrets; creds resolved at send time
    status           text NOT NULL DEFAULT 'pending'
                     CHECK (status IN ('pending','in_flight','succeeded','failed','dead')),
    attempt_count    integer NOT NULL DEFAULT 0,
    max_attempts     integer NOT NULL DEFAULT 5,
    run_after        timestamptz NOT NULL DEFAULT now(),
    locked_at        timestamptz,
    locked_by        text,
    last_error       text,
    last_status_code integer,
    response_hash    text,
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    completed_at     timestamptz,
    CONSTRAINT delivery_job_idem_uq UNIQUE (tenant_id, job_type, destination, event_id)
);

-- The claim index, exactly as the standard writes it: a worker asks for due work, fleet-wide.
CREATE INDEX IF NOT EXISTS delivery_job_claim_ix ON delivery_job (run_after, id)
    WHERE status IN ('pending','in_flight');

-- The tenant-leading read: "what has this account failed to deliver", which the console shows.
CREATE INDEX IF NOT EXISTS delivery_job_tenant_status_ix ON delivery_job (tenant_id, status, created_at DESC);

-- The standard's dead-letter index, kept as written (it already leads with tenant_id).
CREATE INDEX IF NOT EXISTS delivery_job_dead_ix ON delivery_job (tenant_id, created_at DESC)
    WHERE status = 'dead';

-- REAP: an `in_flight` row whose worker died must come back, or the job is stuck forever and the retry
-- ladder never advances. The standard's contract is "reap in_flight older than 5 minutes back to pending".
CREATE OR REPLACE FUNCTION delivery_job_reap(stale_minutes integer DEFAULT 5) RETURNS integer AS $$
DECLARE reaped integer;
BEGIN
    WITH back AS (
        UPDATE delivery_job
           SET status = 'pending',
               locked_at = NULL,
               locked_by = NULL,
               updated_at = now()
         WHERE status = 'in_flight'
           AND locked_at IS NOT NULL
           AND locked_at < now() - make_interval(mins => GREATEST(stale_minutes, 1))
        RETURNING 1
    )
    SELECT count(*) INTO reaped FROM back;
    RETURN reaped;
END;
$$ LANGUAGE plpgsql;

-- NEXT ATTEMPT: the fleet-wide ladder 1m, 5m, 30m, 2h, 6h. Kept in SQL so the worker cannot invent its
-- own backoff (the old per-sender retries were exactly that: five different opinions about retrying).
CREATE OR REPLACE FUNCTION delivery_job_next_run(attempts integer) RETURNS timestamptz AS $$
    SELECT now() + CASE GREATEST(attempts, 1)
        WHEN 1 THEN interval '1 minute'
        WHEN 2 THEN interval '5 minutes'
        WHEN 3 THEN interval '30 minutes'
        WHEN 4 THEN interval '2 hours'
        ELSE interval '6 hours'
    END;
$$ LANGUAGE sql IMMUTABLE;
