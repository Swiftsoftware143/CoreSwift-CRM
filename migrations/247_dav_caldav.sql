-- 247_dav_caldav.sql
-- CalDAV sync (kanban t_06fe2335): Apple Calendar and Thunderbird can subscribe to this workspace's
-- calendar. The CardDAV card (245) shipped the DAV framework, the app-password credential and the
-- Basic-auth principal; this migration gives the CALENDAR rows what a calendar client needs, and
-- nothing else.
--
-- What `events` is: the table began as the calendar table and later grew the webhook/activity
-- columns (source, event_type, payload, processed). Both populations live in ONE table, so every
-- column added here is deliberately scoped: a row is a CALENDAR row when it has a date
-- (`event_date IS NOT NULL`). Activity rows (source='private_email', telnyx, webhook ingest …) carry
-- no `ical_uid`, never appear in the DAV collection, and are not touched by the trigger below.
--
-- ONE WRITER RULE, enforced by the DATABASE and not by five handlers (the same shape 245 used for
-- contacts): the triggers stamps ical_uid / etag / sequence / last_modified on every calendar
-- INSERT and UPDATE, whoever performs it — the console "+ New Event", a CalDAV PUT (which calls the
-- same `events::write` function the console calls), the account-merge UPDATE that repoints a
-- contact, or a writer added next month. A stamp added only to the DAV handler would be half a
-- rule: the first console edit would leave the client holding a stale ETag forever.
--
-- The time zone lives ON THE ROW (`tzid`) because this table stores a LOCAL date + time and no
-- account-level timezone column exists to inherit (tenants.settings carries no timezone key —
-- measured 2026-12-01). The default matches the app's own clock: America/New_York.
--
-- Recurrence is NOT modelled, on purpose. The CalDAV surface advertises VEVENT only and refuses an
-- RRULE / RECURRENCE-ID with a plain sentence rather than storing something it cannot expand.

ALTER TABLE events
    ADD COLUMN IF NOT EXISTS ical_uid uuid,
    ADD COLUMN IF NOT EXISTS etag text,
    ADD COLUMN IF NOT EXISTS tzid text NOT NULL DEFAULT 'America/New_York',
    ADD COLUMN IF NOT EXISTS duration_minutes integer,
    ADD COLUMN IF NOT EXISTS sequence integer NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS last_modified timestamptz NOT NULL DEFAULT now();

-- A calendar row's uid is unique inside its workspace; activity rows carry none, so the index is
-- partial (a unique index over a nullable column would still be fine, but the partial form says
-- exactly what is guaranteed).
CREATE UNIQUE INDEX IF NOT EXISTS events_tenant_ical_uid_key
    ON events (tenant_id, ical_uid)
    WHERE ical_uid IS NOT NULL;

-- The CalDAV collection is read by workspace + date range on every poll; without this the sweep
-- would walk the activity rows too.
CREATE INDEX IF NOT EXISTS idx_events_calendar_date
    ON events (tenant_id, event_date)
    WHERE ical_uid IS NOT NULL;

ALTER TABLE events
    DROP CONSTRAINT IF EXISTS events_duration_minutes_check;
ALTER TABLE events
    ADD CONSTRAINT events_duration_minutes_check
    CHECK (duration_minutes IS NULL OR (duration_minutes > 0 AND duration_minutes <= 10080));

-- Backfill the rows that already are calendar rows (measured 0 live on 2026-12-01, but a fresh
-- database and any restored dump must land in the same shape).
UPDATE events
   SET ical_uid = COALESCE(ical_uid, gen_random_uuid()),
       last_modified = COALESCE(updated_at, created_at, now())
 WHERE event_date IS NOT NULL;

CREATE OR REPLACE FUNCTION events_calendar_stamp() RETURNS trigger AS $$
BEGIN
    -- Only calendar rows are stamped. An activity row keeps ical_uid = NULL and etag = NULL, which
    -- is what keeps it out of the CalDAV collection and out of `GET /api/events?calendar=1`.
    IF NEW.event_date IS NOT NULL OR NEW.ical_uid IS NOT NULL THEN
        IF NEW.ical_uid IS NULL THEN
            NEW.ical_uid := gen_random_uuid();
        END IF;

        IF TG_OP = 'UPDATE' THEN
            -- A revision happened: SEQUENCE moves forward by one (RFC 5545 §3.8.7.4). A caller that
            -- supplies a LARGER sequence (a client sending its own) is honoured, never lowered.
            IF NEW.sequence IS NULL OR NEW.sequence <= COALESCE(OLD.sequence, 0) THEN
                NEW.sequence := COALESCE(OLD.sequence, 0) + 1;
            END IF;
            NEW.last_modified := now();
        ELSE
            NEW.sequence := COALESCE(NEW.sequence, 0);
            NEW.last_modified := COALESCE(NEW.last_modified, now());
        END IF;

        -- A strong ETag over the bytes a client would be handed, so ANY field change moves it.
        NEW.etag := md5(
            NEW.id::text || '|' || NEW.ical_uid::text || '|' || NEW.sequence::text || '|' ||
            to_char(NEW.last_modified AT TIME ZONE 'UTC', 'YYYYMMDDHH24MISSUS') || '|' ||
            COALESCE(NEW.title, '') || '|' || COALESCE(NEW.event_date::text, '') || '|' ||
            COALESCE(NEW.start_time::text, '') || '|' || COALESCE(NEW.end_time::text, '') || '|' ||
            COALESCE(NEW.tzid, '') || '|' || COALESCE(NEW.description, '') || '|' ||
            COALESCE(NEW.location, '') || '|' || COALESCE(NEW.status, '')
        );
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS events_calendar_stamp ON events;
CREATE TRIGGER events_calendar_stamp
    BEFORE INSERT OR UPDATE ON events
    FOR EACH ROW EXECUTE FUNCTION events_calendar_stamp();

COMMENT ON COLUMN events.ical_uid IS
    'CalDAV identity (RFC 5545 UID) of a calendar row; NULL on webhook/activity rows. Minted by the events_calendar_stamp trigger, never by a handler.';
COMMENT ON COLUMN events.etag IS
    'Strong ETag of the row as a client sees it (iCalendar bytes), re-stamped on every calendar write by the trigger.';
COMMENT ON COLUMN events.tzid IS
    'IANA time zone the stored local date+time are expressed in. CalDAV converts to UTC on the wire.';
COMMENT ON COLUMN events.sequence IS
    'iCalendar SEQUENCE — incremented by the trigger on every revision.';
COMMENT ON COLUMN events.last_modified IS
    'When the row last changed; the iCalendar LAST-MODIFIED / DTSTAMP source, and the ctag input.';
