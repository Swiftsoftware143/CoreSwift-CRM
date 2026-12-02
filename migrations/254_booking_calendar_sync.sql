-- 254_booking_calendar_sync.sql
--
-- CORESWIFT IS THE SYSTEM OF RECORD FOR BOOKINGS. A connected Google Calendar (or a phone's
-- CalDAV client) is a MIRROR: it receives every booking as an event, and it reports its own busy
-- time back so a slot the owner is busy in elsewhere is never offered twice.
--
-- WHY the source column lives on the booking row and not in `meta`: "every booking carries its
-- source" is an attribution question ("booking page, missed call, manual, external API"), and a
-- jsonb key cannot be indexed or constrained — a typo in one writer would silently create a
-- fifth source nobody counts. A CHECK is the vocabulary.
--
-- WHY external_ref is unique per workspace: an outside system (MissedCall's light booking) retries
-- on a timeout. Without a database-level key the retry creates a second booking for the same phone
-- call — a double-book, which is the one failure this whole card exists to prevent.

alter table booking_bookings
    -- the tenant, denormalised from the order so the idempotency index and the source counts can be
    -- read without a join on every row.
    add column if not exists tenant_id uuid references tenants(id) on delete cascade,
    -- booking page | missed call | manual (an operator typed it) | external API (a spoke)
    -- Added NULLABLE and backfilled, so re-running this file cannot relabel rows that arrived after
    -- it: a plain `not null default 'booking_page'` would make every later re-run call a manual or
    -- phone booking a page booking.
    add column if not exists source text,
    -- the outside system's own id for this booking; the dedupe key
    add column if not exists external_ref text,
    -- the event this booking wrote into the connected calendar
    add column if not exists external_event_id text,
    -- what was last written, so a reschedule is an UPDATE and not a second event
    add column if not exists external_event_starts timestamptz,
    add column if not exists external_event_ends timestamptz,
    add column if not exists external_synced_at timestamptz,
    add column if not exists external_sync_state text not null default 'pending',
    add column if not exists external_sync_error text;

-- Existing rows predate source tracking. They are NOT relabelled 'booking_page' (the default a new
-- public-page row gets) because that would be a claim nothing measured: 'unknown' is the honest
-- value and the console prints it as "before source tracking".
update booking_bookings set source = 'unknown' where source is null;
alter table booking_bookings alter column source set default 'booking_page';
update booking_bookings set source = 'booking_page' where source is null;
alter table booking_bookings alter column source set not null;

update booking_bookings b
   set tenant_id = o.tenant_id
  from booking_orders o
 where o.id = b.order_id and b.tenant_id is null;

do $$
begin
    if not exists (select 1 from pg_constraint where conname = 'booking_bookings_source_chk') then
        alter table booking_bookings
            add constraint booking_bookings_source_chk
            check (source in ('booking_page', 'missed_call', 'manual', 'external_api', 'unknown'));
    end if;
    if not exists (select 1 from pg_constraint where conname = 'booking_bookings_external_sync_state_chk') then
        alter table booking_bookings
            add constraint booking_bookings_external_sync_state_chk
            check (external_sync_state in ('pending', 'synced', 'cancelled', 'failed'));
    end if;
end $$;

create index if not exists booking_bookings_tenant_idx on booking_bookings (tenant_id);
create index if not exists booking_bookings_sync_idx on booking_bookings (external_sync_state);

-- ONE external reference = ONE booking in that workspace. Partial: a row with no ref (every
-- in-house door) never collides, and the index still refuses a replay at the database level even
-- when two retries race past the SELECT.
create unique index if not exists uq_booking_bookings_tenant_external_ref
    on booking_bookings (tenant_id, external_ref)
    where external_ref is not null;

-- ---------------------------------------------------------------- busy time the calendar owns
--
-- A short-lived cache of the connected calendar's OWN events. Availability subtracts these, and the
-- calendar screen reads them back to say WHY a slot is missing ("Busy: Dentist"). Rows are replaced
-- wholesale on each pull, so the cache can never outlive the event it describes.
create table if not exists booking_external_busy (
    id               uuid primary key default gen_random_uuid(),
    tenant_id        uuid not null references tenants(id) on delete cascade,
    calendar_id      uuid not null references booking_calendars(id) on delete cascade,
    provider         text not null default 'google',
    provider_event_id text not null,
    summary          text not null default '',
    starts_at        timestamptz not null,
    ends_at          timestamptz not null,
    all_day          boolean not null default false,
    fetched_at       timestamptz not null default now(),
    constraint booking_external_busy_span_chk check (ends_at > starts_at),
    -- One provider event, one cache row: a pull that sees it twice cannot block twice.
    constraint booking_external_busy_unique unique (calendar_id, provider_event_id)
);

create index if not exists booking_external_busy_window_idx
    on booking_external_busy (calendar_id, starts_at, ends_at);

-- ---------------------------------------------------------------- per-calendar mirror state
create table if not exists booking_calendar_sync (
    calendar_id          uuid primary key references booking_calendars(id) on delete cascade,
    tenant_id            uuid not null references tenants(id) on delete cascade,
    provider             text not null default 'google',
    last_pull_at         timestamptz,
    last_pull_error      text,
    last_push_at         timestamptz,
    last_push_error      text,
    external_event_count integer not null default 0,
    updated_at           timestamptz not null default now()
);

create index if not exists booking_calendar_sync_tenant_idx on booking_calendar_sync (tenant_id);
