-- 373_calendar_options.sql — CARD 21: the CoreSwift calendar add-on (coreswift-calendar-options).
--
-- Adds new tables ONLY; CoreSwift's own calendar, booking, slot and contact tables are untouched.
-- Body from the vendored crate's migrations/postgres/0001_calendar_options.sql, aligned here to the
-- fleet architecture rules the audit pack enforces:
--   * every table that carries a tenant_id has ROW LEVEL SECURITY enabled AND forced, with one
--     policy keyed on app.tenant_id (the same tenant_id = <uuid text> compare the crate's own SQL
--     filters on, plus app.service = 'on' for the cross-tenant worker);
--   * indexes on a tenant table lead with tenant_id;
--   * status columns carry a CHECK; tenant tables carry created_at;
--   * the FK from cal_staff_links to cal_staff has an index on its leading column.
-- The exclusion constraint on cal_staff_claims is the double-booking guarantee for staff: two rows
-- for the same staff member can never overlap, even when two requests arrive at the same moment.
-- Additive and idempotent (IF NOT EXISTS), so a re-run is harmless.
CREATE EXTENSION IF NOT EXISTS btree_gist;

-- Per-calendar options (round robin, collective, recurring, service menu, seats, routing).
CREATE TABLE IF NOT EXISTS cal_options (
    calendar_id TEXT PRIMARY KEY,
    data        JSONB NOT NULL,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Staff and subcontractors (hours, time zone, service areas live in data).
CREATE TABLE IF NOT EXISTS cal_staff (
    id         TEXT PRIMARY KEY,
    tenant_id  TEXT NOT NULL,
    data       JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS cal_staff_tenant ON cal_staff (tenant_id);

CREATE TABLE IF NOT EXISTS cal_staff_links (
    calendar_id TEXT NOT NULL,
    staff_id    TEXT NOT NULL REFERENCES cal_staff (id) ON DELETE CASCADE,
    priority    INT NOT NULL DEFAULT 100,
    active      BOOLEAN NOT NULL DEFAULT TRUE,
    PRIMARY KEY (calendar_id, staff_id)
);
-- The FK's leading column (the audit's D2 rule; this table carries no tenant_id, so the index is a
-- plain one).
CREATE INDEX IF NOT EXISTS cal_staff_links_staff ON cal_staff_links (staff_id);

-- Service menu.
CREATE TABLE IF NOT EXISTS cal_services (
    id          TEXT PRIMARY KEY,
    calendar_id TEXT NOT NULL,
    data        JSONB NOT NULL
);
CREATE INDEX IF NOT EXISTS cal_services_calendar ON cal_services (calendar_id);

-- Staff time claims. The exclusion constraint is the double-booking guarantee: a second row for the
-- same staff member over an overlapping range is refused by the database itself.
CREATE TABLE IF NOT EXISTS cal_staff_claims (
    id          UUID PRIMARY KEY,
    hold_ref    UUID NOT NULL,
    slot        INT NOT NULL,
    staff_id    TEXT NOT NULL,
    calendar_id TEXT NOT NULL,
    during      TSTZRANGE NOT NULL,
    status      TEXT NOT NULL CHECK (status IN ('held', 'booked')),
    expires_at  TIMESTAMPTZ,
    booking_id  TEXT,
    CONSTRAINT cal_staff_no_overlap EXCLUDE USING gist (staff_id WITH =, during WITH &&)
);
CREATE INDEX IF NOT EXISTS cal_staff_claims_hold ON cal_staff_claims (hold_ref);
CREATE INDEX IF NOT EXISTS cal_staff_claims_booking ON cal_staff_claims (booking_id);

CREATE TABLE IF NOT EXISTS cal_rr_state (
    calendar_id      TEXT NOT NULL,
    staff_id         TEXT NOT NULL,
    last_assigned_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (calendar_id, staff_id)
);

-- The add-on's record of bookings it made (CoreSwift's own booking row is the source of truth
-- for the booking itself; id = CoreSwift's booking id).
CREATE TABLE IF NOT EXISTS cal_bookings (
    id          TEXT PRIMARY KEY,
    tenant_id   TEXT NOT NULL,
    calendar_id TEXT NOT NULL,
    status      TEXT NOT NULL CHECK (status IN ('booked', 'cancelled')),
    starts_at   TIMESTAMPTZ,
    ends_at     TIMESTAMPTZ,
    start_date  DATE,
    end_date    DATE,
    staff_ids   TEXT[] NOT NULL DEFAULT '{}',
    series_id   UUID,
    data        JSONB NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS cal_bookings_calendar ON cal_bookings (tenant_id, calendar_id, starts_at);

CREATE TABLE IF NOT EXISTS cal_series (
    id          UUID PRIMARY KEY,
    tenant_id   TEXT NOT NULL,
    calendar_id TEXT NOT NULL,
    data        JSONB NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Manual dispatch queue (no coverage, or everyone busy).
CREATE TABLE IF NOT EXISTS cal_unassigned (
    id          UUID PRIMARY KEY,
    tenant_id   TEXT NOT NULL,
    calendar_id TEXT NOT NULL,
    status      TEXT NOT NULL CHECK (status IN ('open', 'assigned', 'closed')),
    created_at  TIMESTAMPTZ NOT NULL,
    data        JSONB NOT NULL
);
CREATE INDEX IF NOT EXISTS cal_unassigned_calendar ON cal_unassigned (tenant_id, calendar_id, status);

CREATE TABLE IF NOT EXISTS cal_idempotency (
    tenant_id  TEXT NOT NULL,
    key        TEXT NOT NULL,
    response   JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, key)
);

-- ---------------------------------------------------------------------------------------------
-- The crates' connect-apps tables (they live here too because cal_api_keys.peek is read by the
-- request's database scope before any handler runs).
-- ---------------------------------------------------------------------------------------------

-- ROW LEVEL SECURITY, tenant_id TEXT. app.tenant_id is the uuid text the app's db scope writes on
-- every connection (`src/db.rs::apply_scope`); app.service = 'on' is the declared cross-tenant
-- system work (the webhook worker, the public booking widget, the iCal feed).
ALTER TABLE cal_staff ENABLE ROW LEVEL SECURITY;
ALTER TABLE cal_staff FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON cal_staff;
CREATE POLICY tenant_isolation ON cal_staff FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on');

ALTER TABLE cal_bookings ENABLE ROW LEVEL SECURITY;
ALTER TABLE cal_bookings FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON cal_bookings;
CREATE POLICY tenant_isolation ON cal_bookings FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on');

ALTER TABLE cal_series ENABLE ROW LEVEL SECURITY;
ALTER TABLE cal_series FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON cal_series;
CREATE POLICY tenant_isolation ON cal_series FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on');

ALTER TABLE cal_unassigned ENABLE ROW LEVEL SECURITY;
ALTER TABLE cal_unassigned FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON cal_unassigned;
CREATE POLICY tenant_isolation ON cal_unassigned FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on');

ALTER TABLE cal_idempotency ENABLE ROW LEVEL SECURITY;
ALTER TABLE cal_idempotency FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON cal_idempotency;
CREATE POLICY tenant_isolation ON cal_idempotency FOR ALL
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '') OR current_setting('app.service', true) = 'on');
