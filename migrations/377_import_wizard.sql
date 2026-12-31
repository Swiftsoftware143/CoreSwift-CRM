-- Tables owned by the importer. Nothing here changes an existing CoreSwift table.
CREATE TABLE IF NOT EXISTS import_jobs (
    id              uuid PRIMARY KEY,
    tenant_id       uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    user_id         uuid,
    platform        text NOT NULL,
    filename        text NOT NULL,
    file            bytea,                       -- cleared when the import finishes
    status          text NOT NULL DEFAULT 'mapping'
                    CHECK (status IN ('mapping','running','done','failed','undoing','undone')),
    plan            jsonb NOT NULL,
    settings        jsonb NOT NULL,
    total_rows      int  NOT NULL,
    next_row        int  NOT NULL DEFAULT 0,     -- restart point after a crash
    created_count   int  NOT NULL DEFAULT 0,
    updated_count   int  NOT NULL DEFAULT 0,
    unchanged_count int  NOT NULL DEFAULT 0,
    skipped_count   int  NOT NULL DEFAULT 0,
    created_fields  uuid[] NOT NULL DEFAULT '{}',
    created_tags    uuid[] NOT NULL DEFAULT '{}',
    hold            boolean NOT NULL DEFAULT true, -- automations stay off until released
    error           text,
    undo_kept       int,
    created_at      timestamptz NOT NULL DEFAULT now(),
    finished_at     timestamptz
);
CREATE INDEX IF NOT EXISTS import_jobs_tenant ON import_jobs (tenant_id, created_at DESC);

-- One line per contact touched. This is what makes Undo possible.
CREATE TABLE IF NOT EXISTS import_changes (
    job_id        uuid NOT NULL REFERENCES import_jobs(id) ON DELETE CASCADE,
    tenant_id     uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    contact_id    uuid NOT NULL,
    created       boolean NOT NULL,
    before        jsonb NOT NULL DEFAULT '{}',
    after         jsonb NOT NULL DEFAULT '{}',
    custom_before jsonb NOT NULL DEFAULT '{}',
    custom_after  jsonb NOT NULL DEFAULT '{}',
    tags_added    uuid[] NOT NULL DEFAULT '{}',
    notes_added   text[] NOT NULL DEFAULT '{}',   -- the EXACT note lines the import wrote into contacts.notes
    stamp         timestamptz NOT NULL,
    PRIMARY KEY (job_id, contact_id)
);
CREATE INDEX IF NOT EXISTS import_changes_contact ON import_changes (contact_id);

CREATE TABLE IF NOT EXISTS import_issues (
    id       bigserial PRIMARY KEY,
    job_id   uuid NOT NULL REFERENCES import_jobs(id) ON DELETE CASCADE,
    tenant_id uuid NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    row_no   int  NOT NULL,                      -- row number as seen in the spreadsheet
    skipped  boolean NOT NULL,
    message  text NOT NULL,
    raw      jsonb NOT NULL
);
CREATE INDEX IF NOT EXISTS import_issues_job ON import_issues (job_id, row_no);

-- The automation engine must call this before enrolling a contact.
--   import_on_hold(contact)       contact was created by an import not yet released
--   import_on_hold(contact, tag)  also true if that tag was added by an unreleased import
CREATE OR REPLACE FUNCTION import_on_hold(p_contact uuid, p_tag uuid DEFAULT NULL)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM import_changes c JOIN import_jobs j ON j.id = c.job_id
        WHERE c.contact_id = p_contact AND j.hold AND j.status <> 'undone'
          AND (c.created OR p_tag = ANY (c.tags_added)))
$$;

-- FORCED ROW-LEVEL SECURITY (the standard tenant_isolation policy, migrations 277 / 356 / 357).
-- Every table that carries tenant_id is ENABLE + FORCE RLS, and the app runs as the non-owner
-- role; its boot gate counts tenant tables and refuses a posture with any of them unforced.
ALTER TABLE import_jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE import_jobs FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON import_jobs;
CREATE POLICY tenant_isolation ON import_jobs
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE import_changes ENABLE ROW LEVEL SECURITY;
ALTER TABLE import_changes FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON import_changes;
CREATE POLICY tenant_isolation ON import_changes
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

ALTER TABLE import_issues ENABLE ROW LEVEL SECURITY;
ALTER TABLE import_issues FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON import_issues;
CREATE POLICY tenant_isolation ON import_issues
    FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
