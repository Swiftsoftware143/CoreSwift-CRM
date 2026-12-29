-- flow-canvas: block-map automation canvas for CoreSwift.
-- Rename this file to CoreSwift's next free migration number.
-- All tables are prefixed canvas_ so nothing clashes with existing tables.
-- tenant_id is TEXT so it fits whatever CoreSwift uses (uuid or integer as text).

CREATE TABLE IF NOT EXISTS canvas_flows (
    id                UUID PRIMARY KEY,
    tenant_id         TEXT NOT NULL,
    name              TEXT NOT NULL,
    automation_type   TEXT NOT NULL DEFAULT 'custom',
    description       TEXT NOT NULL DEFAULT '',
    status            TEXT NOT NULL DEFAULT 'draft',      -- draft | published | archived
    enabled           BOOLEAN NOT NULL DEFAULT FALSE,     -- runs only when TRUE and published
    draft             JSONB NOT NULL DEFAULT '{"nodes":[],"edges":[]}',
    settings          JSONB NOT NULL DEFAULT '{}',
    revision          BIGINT NOT NULL DEFAULT 1,
    published_version INTEGER,
    trigger_types     TEXT[] NOT NULL DEFAULT '{}',       -- start block types of the live version
    legacy_rule_id    TEXT,
    template_key      TEXT,
    created_by        TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS canvas_flows_tenant ON canvas_flows (tenant_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS canvas_flows_live ON canvas_flows USING GIN (trigger_types) WHERE enabled AND status = 'published';
CREATE UNIQUE INDEX IF NOT EXISTS canvas_flows_legacy ON canvas_flows (tenant_id, legacy_rule_id) WHERE legacy_rule_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS canvas_flow_versions (
    flow_id      UUID NOT NULL REFERENCES canvas_flows(id) ON DELETE CASCADE,
    version      INTEGER NOT NULL,
    tenant_id    TEXT NOT NULL,
    graph        JSONB NOT NULL,
    settings     JSONB NOT NULL DEFAULT '{}',
    published_by TEXT,
    published_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (flow_id, version)
);

CREATE TABLE IF NOT EXISTS canvas_enrollments (
    id           UUID PRIMARY KEY,
    tenant_id    TEXT NOT NULL,
    flow_id      UUID NOT NULL REFERENCES canvas_flows(id) ON DELETE CASCADE,
    version      INTEGER NOT NULL,
    contact_id   TEXT NOT NULL,
    status       TEXT NOT NULL,                     -- active | waiting | completed | exited | failed
    cursor_node  TEXT,
    cursor_visit INTEGER NOT NULL DEFAULT 1,
    visits       JSONB NOT NULL DEFAULT '{}',
    context      JSONB NOT NULL DEFAULT '{}',
    wake_at      TIMESTAMPTZ,
    lease_until  TIMESTAMPTZ,
    attempts     INTEGER NOT NULL DEFAULT 0,
    last_error   TEXT,
    started_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at  TIMESTAMPTZ
);
-- One open run per contact per automation.
CREATE UNIQUE INDEX IF NOT EXISTS canvas_enrollments_one_open ON canvas_enrollments (flow_id, contact_id) WHERE status IN ('active', 'waiting');
CREATE INDEX IF NOT EXISTS canvas_enrollments_due ON canvas_enrollments (wake_at) WHERE status = 'waiting';
CREATE INDEX IF NOT EXISTS canvas_enrollments_flow ON canvas_enrollments (tenant_id, flow_id, started_at DESC);
CREATE INDEX IF NOT EXISTS canvas_enrollments_contact ON canvas_enrollments (tenant_id, flow_id, contact_id, started_at DESC);

-- Audit log and idempotency: one row per block run.
CREATE TABLE IF NOT EXISTS canvas_steps (
    id              BIGSERIAL PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    tenant_id       TEXT NOT NULL,
    enrollment_id   UUID NOT NULL REFERENCES canvas_enrollments(id) ON DELETE CASCADE,
    flow_id         UUID NOT NULL,
    node_id         TEXT NOT NULL,
    node_type       TEXT NOT NULL,
    outcome         TEXT NOT NULL,                  -- running | ok | skipped | deferred | failed
    port            TEXT,
    wait_until      TIMESTAMPTZ,
    detail          JSONB NOT NULL DEFAULT '{}',
    started_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at     TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS canvas_steps_enrollment ON canvas_steps (enrollment_id, id);

CREATE TABLE IF NOT EXISTS canvas_date_runs (
    tenant_id TEXT NOT NULL,
    flow_id   UUID NOT NULL,
    node_id   TEXT NOT NULL,
    run_date  DATE NOT NULL,
    PRIMARY KEY (tenant_id, flow_id, node_id, run_date)
);

CREATE TABLE IF NOT EXISTS canvas_brand_profiles (
    tenant_id  TEXT PRIMARY KEY,
    profile    JSONB NOT NULL DEFAULT '{}',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
