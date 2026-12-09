-- Phase 0 chassis 2/5: the RLS PILOT on one table (ARCHITECTURE.md v1, decision 4 + security rules S1/S2).
--
-- WHY THIS TABLE FIRST: `delivery_job` is the one tenant table whose only readers are code written this week
-- against the outbox module, so a policy mistake here cannot break a customer-facing flow. It is the pilot,
-- not the rollout: 211 other tables stay untouched until this one is proved with a cross-tenant test.
--
-- WHY THE POLICY BINDS (measured, not assumed): the application connects as `app_coreswiftcrm`, and the table
-- is owned by `swift`. Because the app role is NOT the table owner, ordinary ENABLE ROW LEVEL SECURITY binds
-- it — the standard's own trap ("RLS run as the table owner is inert") does not apply to this deployment.
-- FORCE is deliberately NOT set in this migration: `swift` is also the role the fleet's ops tooling uses, and
-- forcing policies onto it would lock the claim/reap workers out of global access mid-flight. The privileged
-- paths below are made explicit instead, with SECURITY DEFINER, which is the standard's own pattern for work
-- that legitimately spans tenants.
--
-- THE GUC: every request-scoped query sets `app.tenant_id` with SET LOCAL inside its transaction. With the GUC
-- unset, `current_setting(..., true)` returns NULL and the policy matches NOTHING — fail closed, never
-- fail open. A handler that forgets to set it reads zero rows, which is a visible bug, not a silent leak.

ALTER TABLE delivery_job ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS delivery_job_tenant_isolation ON delivery_job;
CREATE POLICY delivery_job_tenant_isolation ON delivery_job
    USING (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::uuid);

-- The claim is FLEET-WIDE by design: one worker serves every tenant on the box, so it cannot be tenant-scoped.
-- It becomes a SECURITY DEFINER function owned by the table owner, which is the only sanctioned way to read
-- across tenants — an explicit, auditable hole rather than a policy that quietly matches everything.
CREATE OR REPLACE FUNCTION delivery_job_claim(worker_name text, lim integer)
RETURNS TABLE (
    id uuid, tenant_id uuid, job_type text, destination text,
    payload jsonb, attempt_count integer, max_attempts integer
)
LANGUAGE sql
SECURITY DEFINER
SET search_path = public
AS $$
    UPDATE delivery_job j
       SET status = 'in_flight', locked_at = now(), locked_by = worker_name, updated_at = now()
     WHERE j.id IN (
           SELECT dj.id FROM delivery_job dj
            WHERE dj.status = 'pending' AND dj.run_after <= now()
            ORDER BY dj.run_after, dj.id
            LIMIT GREATEST(lim, 1)
            FOR UPDATE SKIP LOCKED)
    RETURNING j.id, j.tenant_id, j.job_type, j.destination, j.payload, j.attempt_count, j.max_attempts;
$$;

-- The reaper is fleet-wide for the same reason, and it already existed with the wrong security posture:
-- it must touch rows of every tenant, so it is made SECURITY DEFINER explicitly rather than by accident.
CREATE OR REPLACE FUNCTION delivery_job_reap(stale_minutes integer DEFAULT 5)
RETURNS integer
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = public
AS $$
DECLARE reaped integer;
BEGIN
    WITH back AS (
        UPDATE delivery_job
           SET status = 'pending', locked_at = NULL, locked_by = NULL, updated_at = now()
         WHERE status = 'in_flight'
           AND locked_at IS NOT NULL
           AND locked_at < now() - make_interval(mins => GREATEST(stale_minutes, 1))
        RETURNING 1
    )
    SELECT count(*) INTO reaped FROM back;
    RETURN reaped;
END;
$$;

-- Only the app role may execute the privileged paths; PUBLIC must not inherit them by default.
REVOKE ALL ON FUNCTION delivery_job_claim(text, integer) FROM PUBLIC;
REVOKE ALL ON FUNCTION delivery_job_reap(integer) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION delivery_job_claim(text, integer) TO app_coreswiftcrm;
GRANT EXECUTE ON FUNCTION delivery_job_reap(integer) TO app_coreswiftcrm;
