-- 299 — THE AI'S MULTI-ACTION LAYER (David 2026-12-13, roadmap idea 2: "one instruction, several
-- actions ... with a preview and confirmation before anything is written").
--
-- A plan is written HERE, server-side, before the human sees it, and `apply` takes only its id. That
-- is the whole safety property: the browser never hands back a plan it could have edited, so a
-- tampered page cannot turn "file this in Invoices" into a different set of rows. The table also
-- carries who applied it and when, so a double press is visible rather than merely prevented.
CREATE TABLE IF NOT EXISTS ai_action_plans (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id    uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    instruction  text NOT NULL,
    message_id   uuid,
    plan         jsonb NOT NULL,
    created_by   uuid,
    created_at   timestamptz NOT NULL DEFAULT now(),
    applied_at   timestamptz,
    applied_by   uuid,
    result       jsonb
);

CREATE INDEX IF NOT EXISTS ai_action_plans_tenant_recent_idx
    ON ai_action_plans (tenant_id, created_at DESC);

-- Tenant isolation, matching every other tenant table: the policy reads the SAME settings the app
-- sets per request/job (src/db.rs), so a plan is only ever visible to the account that made it. A
-- request that arrives with no tenant identity sees nothing and can write nothing — fail-closed.
ALTER TABLE ai_action_plans ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS ai_action_plans_tenant_isolation ON ai_action_plans;
CREATE POLICY ai_action_plans_tenant_isolation ON ai_action_plans
    USING (
        tenant_id = (NULLIF(current_setting('app.tenant_id', true), ''))::uuid
        OR current_setting('app.service', true) = 'on'
    )
    WITH CHECK (
        tenant_id = (NULLIF(current_setting('app.tenant_id', true), ''))::uuid
        OR current_setting('app.service', true) = 'on'
    );
