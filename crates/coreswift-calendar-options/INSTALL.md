# Installing coreswift-calendar-options into CoreSwift

For CoreSwift's developer bot. This crate adds options on top of CoreSwift's three calendar
types (Appointment, Ad slots / capacity, Date range). It doesn't replace them. CoreSwift still
writes every booking row, and its existing checks still run, including the slot no-oversell
rule.

What it adds:

| Option | Works on | What it does |
|---|---|---|
| Round robin | Appointment, Date range | Rotates bookings across staff, or gives them to whoever is free (strategies: `rotate`, `least_booked`, `priority`). |
| Collective | Appointment, Date range | Offers a time only when everyone required is free, then books all of them. |
| Recurring | Appointment | Books a weekly, every-N-weeks, monthly-by-date or monthly-by-weekday visit once and repeats it. You can choose all-or-nothing or skip-conflicts, and the same tech can be kept on every visit. |
| Service menu | Appointment, Date range | Several services on one calendar, each with its own length, price, per-day price, buffers and allowed staff. |
| Group seats | Ad slots / capacity | One booking can take several seats on a slot, with min/max seats per booking and optional attendee names. |
| Service-area routing | Appointment, Date range | Each staff member or subcontractor has areas (zips or zip prefixes, a radius in miles, states, counties, or nationwide). The customer's address picks who is eligible, and round robin runs among them. Each person keeps their own hours and time zone. |
| Manual dispatch | Appointment, Date range | When nobody covers an address, the request is still kept for the owner to assign by hand. Optionally the same happens when everyone is busy. |
| Connect your own app | All | Account API keys (hashed, scoped read/book, revocable, rate limited), a `/v1` booking API, signed webhooks with retries and a delivery log, and iCal feed links. See API.md. |
| MCP server | All | `/api/calendar-options/mcp` (streamable HTTP) so agents like Claude, Hermes and Agent Hub agents can read availability and book. It uses the same API keys and scopes. See MCP.md. |

Every feature is switched on by default. A calendar with no staff and no services behaves
exactly as it does today, so nothing changes for existing calendars until someone sets one up.
The crate itself sends nothing to customers. Booking events call CoreSwift's own automation
hook, which keeps its existing switches. Webhooks only go to URLs an account owner added
themselves.

## 0. Back up the database first

```bash
pg_dump --format=custom --file=coreswift-before-calendar-options-$(date +%Y%m%d-%H%M).dump "$DATABASE_URL"
```

Keep the file until the new options have been checked live. The migrations only add new
`cal_*` tables and the `btree_gist` extension. They don't alter or drop anything that exists.

## 1. Add the crate

Copy this folder into the CoreSwift workspace (for example `crates/coreswift-calendar-options`)
and add it to CoreSwift's `Cargo.toml`:

```toml
coreswift-calendar-options = { path = "crates/coreswift-calendar-options", features = ["postgres"] }
```

Version alignment: this crate uses axum 0.8 and sqlx 0.9 (Postgres, runtime-tokio). They must
match CoreSwift's versions so the `Router` and `PgPool` types line up. If CoreSwift uses
different versions, change the two lines in this crate's `Cargo.toml` to match. The SQL calls
are plain `sqlx::query(...)`, so nothing else should need to change.

Features: `http` (default) sends webhooks over HTTPS with rustls. `postgres` builds `PgStore`.

## 2. Run the migrations (in this order)

1. `migrations/postgres/0001_calendar_options.sql`: options, staff, links, services, staff time
   claims (with the exclusion constraint that blocks double booking), round-robin state,
   booking records, series, dispatch queue, idempotency.
2. `migrations/postgres/0002_connect_apps.sql`: API keys, webhooks, webhook delivery log, feed
   tokens.

You can do this one of two ways:
- Copy both files into CoreSwift's own sqlx migrations folder with its next numbers. This is
  better if CoreSwift runs `sqlx migrate`.
- Or call `PgStore::migrate()` once at startup. The SQL uses `IF NOT EXISTS`, so it's safe to
  run again.

The database role needs permission for `CREATE EXTENSION btree_gist`. If it doesn't have it, a
superuser runs `CREATE EXTENSION IF NOT EXISTS btree_gist;` first.

## 3. Implement `CoreSwiftHost` against CoreSwift's tables

`examples/wire_into_coreswift.rs` has the skeleton with a note on every method. In short:

| Method | Point it at |
|---|---|
| `calendar`, `list_calendars` | CoreSwift's calendars table. Map the types: Calendly-style to `Appointment`, ad/capacity slots to `Inventory`, date range to `DateRange`. Weekly hours become `WeeklyHours` (`{"mon":[{"start":"09:00","end":"11:00"}],...}`) in the calendar's time zone. |
| `calendar_busy` | Existing bookings and blocks on that calendar (include "look busy" blocks). |
| `list_slots`, `slot` | The existing slots table, with `remaining`. |
| `upsert_contact` | The existing find-or-create-contact used by the booking page. |
| `create_booking` | The existing booking insert. For slots it must take seats atomically: `UPDATE slots SET remaining = remaining - $seats WHERE id = $slot AND remaining >= $seats`, and refuse when 0 rows change. That keeps the no-oversell guarantee your bot proved at 20 rounds × 50 buyers. For staff-less appointment calendars, keep CoreSwift's existing clash check. |
| `reschedule_booking` | Update time or dates. A slot move takes seats on the new slot and gives them back on the old one, in one transaction. |
| `cancel_booking` | The existing cancel (it returns slot seats). |
| `on_booking_event` | Fire the same automation trigger the booking page fires today. |
| `geocode` (optional) | Address or zip to lat/lon, used only for radius service areas. Without it, radius areas match only when the request includes `lat`/`lon`. |
| `staff_external_busy` (optional) | A staff member's own CoreSwift or synced calendar. Bookings made through the add-on are already counted. |
| `authorize` | `Manage`: the signed-in user owns the calendar (or the account when `calendar_id` is None). `PublicBook`: the calendar is published. |

Also wire CoreSwift's own cancel flow (its UI and older routes) to call
`engine.on_host_cancelled(booking_id)`. That frees the staff member's time and sends the
cancel webhook. Bookings the add-on never saw are ignored.

## 4. Mount the routes

```rust
let store = Arc::new(PgStore::new(pool.clone()));
let host = Arc::new(CoreSwiftAdapter { pool });
let engine = Arc::new(coreswift_calendar_options::engine_from_env(store, host));

let app = existing_router
    // Signed-in owner routes. CoreSwift's auth middleware must insert Extension<AuthContext>.
    .nest("/api", api::owner_router(engine.clone()).layer(middleware::from_fn(coreswift_auth)))
    // Public booking page / embed (no sign-in).
    .nest("/api", api::widget_router(engine.clone()))
    // Customer's own app, API key auth (served at /v1/...).
    .merge(api::public_api_router(engine.clone()))
    // Calendar feed links (served at /api/ical/{token}.ics).
    .merge(api::feed_router(engine.clone()))
    // MCP server for agents, API key auth (served at /api/calendar-options/mcp).
    .merge(api::mcp_router(engine.clone()));
```

The routes are listed in API.md, and the MCP tools in MCP.md. The owner routes are under `/calendar-options/...` and the
widget routes under `/booking/{calendar_id}/...`. Rename the prefixes in `src/api/*.rs` if they
clash with existing CoreSwift paths.

The booking page and embed change in one way: call `GET /booking/{id}/setup` to decide what to
show (services, a staff picker, an address field when `location_required` is true, repeat
choices, seats), then use `/booking/{id}/availability` and `/booking/{id}/book`.

## 5. Webhook worker

```rust
coreswift_calendar_options::spawn_webhook_worker(engine.clone(), std::time::Duration::from_secs(15));
```

This sends queued events to the URLs account owners added. It retries at 1 min, 5 min, 30 min,
2 h, 6 h, 12 h and 24 h, then marks the delivery dead. Only https URLs to public addresses are
accepted, checked again at send time, with no redirects. To hold all webhook sending, leave this
line out or set `CALENDAR_FEATURE_WEBHOOK_DELIVERY=off`. Events then wait in the log.

## 6. Switches

Every switch is on by default. Turn any one off with an environment variable set to `off`:

`CALENDAR_FEATURE_ROUND_ROBIN`, `_COLLECTIVE`, `_RECURRING`, `_SERVICE_MENU`, `_GROUP_SEATS`,
`_TERRITORY_ROUTING`, `_UNASSIGNED_FALLBACK`, `_API_KEYS`, `_PUBLIC_API`, `_WEBHOOKS`,
`_WEBHOOK_DELIVERY`, `_ICAL_FEEDS`, `_MCP`.

Per-calendar options (`PUT /calendar-options/calendars/{id}/options`) start at these values:
round robin with `rotate`, customers can't pick staff, service menu on once services exist,
recurring allowed (weekly / monthly date / monthly weekday, up to 12 visits, every 1–4,
all-or-nothing, keep the same tech), seats 1–10 per booking, routing on once any staff member
has an area, dispatch fallback on for no coverage and off when everyone is busy, 10-minute
holds, and date ranges counted inclusive (Jan 1 to Jan 3 = 3 days).

Check one thing against CoreSwift: whether its date-range price counts days inclusive (the
bot's test, 3 days at $50 = $150, suggests yes). If it counts nights instead, set
`range_end_inclusive: false`. CoreSwift's own price always wins anyway, because
`create_booking` returns it.

`recurring.auto_extend` is off, and the crate has no job that books visits by itself.

## 7. Check it

```bash
cargo test                                   # 56 offline tests, no database needed
CALENDAR_TEST_DATABASE_URL=postgres://user@localhost/scratch_db \
  cargo test --features postgres --test pg   # Postgres store, incl. 20 rounds x 50 buyers
```

Only point `CALENDAR_TEST_DATABASE_URL` at a scratch database. That test empties the `cal_*`
tables.

After deploying, here's a quick live check on a test calendar:
1. Add two staff members, one with `{"type":"zips","zips":["331*"]}`.
2. `GET /booking/{id}/setup` should show `location_required: true`.
3. Ask for availability with zip 33139, book, then try to book the same staff member at the same
   time and expect a 409.
4. Book with a zip nobody covers and expect `"result":"requested"` in the dispatch list.
5. Delete the test calendar and the staff when done.

## Files

```
src/engine.rs      availability, booking, series, reschedule, cancel, dispatch, webhook queue
src/model.rs       all types and defaults
src/host.rs        CoreSwiftHost trait (CoreSwift implements this)
src/store.rs       OptionsStore trait; memory.rs (tests) and pg.rs (Postgres)
src/territory.rs   service-area matching
src/recurring.rs   repeat dates (DST-safe)
src/time.rs        weekly hours, intervals
src/keys.rs        API keys, feed tokens, rate limiter
src/webhooks.rs    signing, retries, URL safety, HTTPS sender
src/ical.rs        .ics feed
src/api/           Axum routes (owner.rs, public.rs, mcp.rs)
migrations/postgres/0001_calendar_options.sql, 0002_connect_apps.sql
examples/wire_into_coreswift.rs
API.md             routes with example requests
MCP.md             connecting agents, tool list, example calls, key scopes
```
