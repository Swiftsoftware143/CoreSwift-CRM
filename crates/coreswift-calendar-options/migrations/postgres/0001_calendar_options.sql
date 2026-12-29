-- coreswift-calendar-options: booking options on top of CoreSwift's three calendar types.
-- Adds new tables only. CoreSwift's existing calendar, booking and slot tables are not touched.
-- Back up the database before running (see INSTALL.md).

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

-- Service menu.
CREATE TABLE IF NOT EXISTS cal_services (
    id          TEXT PRIMARY KEY,
    calendar_id TEXT NOT NULL,
    data        JSONB NOT NULL
);
CREATE INDEX IF NOT EXISTS cal_services_calendar ON cal_services (calendar_id);

-- Staff time claims. The exclusion constraint is the double-booking guarantee: two rows for the
-- same staff member can never overlap, even when requests arrive at the same moment.
-- Expired holds are deleted inside the claiming transaction before inserting.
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

-- The add-on's record of bookings it made (CoreSwift's own booking row is still the source of truth
-- for the booking itself; id = CoreSwift's booking id).
CREATE TABLE IF NOT EXISTS cal_bookings (
    id          TEXT PRIMARY KEY,
    tenant_id   TEXT NOT NULL,
    calendar_id TEXT NOT NULL,
    status      TEXT NOT NULL,
    starts_at   TIMESTAMPTZ,
    ends_at     TIMESTAMPTZ,
    start_date  DATE,
    end_date    DATE,
    staff_ids   TEXT[] NOT NULL DEFAULT '{}',
    series_id   UUID,
    data        JSONB NOT NULL,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS cal_bookings_calendar ON cal_bookings (calendar_id, starts_at);
CREATE INDEX IF NOT EXISTS cal_bookings_staff ON cal_bookings USING gin (staff_ids);

CREATE TABLE IF NOT EXISTS cal_series (
    id          UUID PRIMARY KEY,
    tenant_id   TEXT NOT NULL,
    calendar_id TEXT NOT NULL,
    data        JSONB NOT NULL
);

-- Manual dispatch queue (no coverage, or everyone busy).
CREATE TABLE IF NOT EXISTS cal_unassigned (
    id          UUID PRIMARY KEY,
    tenant_id   TEXT NOT NULL,
    calendar_id TEXT NOT NULL,
    status      TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL,
    data        JSONB NOT NULL
);
CREATE INDEX IF NOT EXISTS cal_unassigned_calendar ON cal_unassigned (calendar_id, status);

CREATE TABLE IF NOT EXISTS cal_idempotency (
    tenant_id  TEXT NOT NULL,
    key        TEXT NOT NULL,
    response   JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, key)
);
