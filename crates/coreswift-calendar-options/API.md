# CoreSwift Calendar API

This is for a customer's own app or site, so bookings made there go straight into their CoreSwift
CRM. Each booking matches or creates the CRM contact and runs the account's CoreSwift
automations, the same as a booking made on the CoreSwift booking page.

Replace `https://YOUR-CORESWIFT-HOST` with CoreSwift's address. Times are ISO 8601 in UTC
(`2027-01-05T15:00:00Z`). Dates are `YYYY-MM-DD`. Money is in cents.

## Ways to connect

| Want | Use |
|---|---|
| No-code site | The CoreSwift booking link or embed. Nothing else is needed. |
| Your own app | An API key and the `/v1` routes below. |
| Your app hears about changes | Webhooks (`booking.created`, `booking.rescheduled`, `booking.cancelled`, `dispatch.request_created`). |
| Bookings in Google or Apple Calendar | A calendar feed link (iCal). |

## 1. Get an API key (account owner, signed in to CoreSwift)

```http
POST /api/calendar-options/api-keys
{ "name": "My booking app", "scopes": ["read", "book"] }
```
```json
{ "key": "cswk_5b1f…", "api_key": { "id": "…", "prefix": "cswk_5b1f2a", "scopes": ["read","book"] },
  "note": "Copy this key now. It won't be shown again." }
```

- `read` lets the app list calendars and read availability and bookings. `book` lets it create,
  reschedule and cancel.
- Only a SHA-256 hash of the key is stored. Lost keys can't be shown again: make a new one.
- Revoke: `POST /api/calendar-options/api-keys/{id}/revoke`.
- Each key gets 120 requests a minute. Over that, the API answers `429`.

Send the key on every call:

```
Authorization: Bearer cswk_5b1f…
```

(or `X-Api-Key: cswk_5b1f…`)

## 2. List calendars

```bash
curl https://YOUR-CORESWIFT-HOST/v1/calendars -H "Authorization: Bearer $KEY"
```
```json
{ "calendars": [ { "id": "cal_42", "name": "Pool service", "kind": "appointment", "timezone": "America/New_York" } ] }
```

`kind` is `appointment`, `inventory` (ad slots / capacity slots) or `date_range`.

## 3. What to show on the form

```bash
curl https://YOUR-CORESWIFT-HOST/v1/calendars/cal_42 -H "Authorization: Bearer $KEY"
```
```json
{
  "calendar": { "id": "cal_42", "name": "Pool service", "kind": "appointment", "timezone": "America/New_York" },
  "services": [ { "id": "svc_1", "name": "Weekly clean", "duration_minutes": 45, "price_cents": 6500 } ],
  "service_required": true,
  "staff_choice": [],
  "location_required": true,
  "recurring": { "frequencies": ["weekly","monthly_date","monthly_weekday"], "max_occurrences": 12, "max_interval": 4 },
  "seats": null
}
```

When `location_required` is true, send the customer's address. A zip is the minimum, and `state`,
`county`, `lat`/`lon` help. This happens when the calendar routes jobs to staff or
subcontractors by service area.

## 4. Availability

```bash
curl "https://YOUR-CORESWIFT-HOST/v1/calendars/cal_42/availability?service_id=svc_1&zip=33139&state=FL&days=7&tz=America/Chicago" \
  -H "Authorization: Bearer $KEY"
```

Query parameters: `from`, `to`, `days` (default 14, max 62), `service_id`, `staff_id`, `seats`,
`tz` (show times in the customer's zone), `address`, `zip`, `state`, `county`, `lat`, `lon`.
The same fields can go in a JSON body to `POST /v1/calendars/{id}/availability`, with the
address under `"location": { ... }`.

```json
{
  "calendar_id": "cal_42", "kind": "appointment", "timezone": "America/Chicago",
  "coverage": "covered", "request_only": false,
  "duration_minutes": 45, "price_cents": 6500,
  "times": [ { "starts_at": "2027-01-05T14:00:00Z", "ends_at": "2027-01-05T14:45:00Z",
               "local": "Tue Jan 5, 8:00 AM CST", "staff_free": 2 } ],
  "dates": [], "slots": []
}
```

- Appointment calendars fill `times`. Date-range calendars fill `dates`. Slot calendars fill
  `slots` (with `slot_id`, `remaining` and price for the seats asked).
- `coverage` is `not_routed`, `covered` or `no_coverage`. With `no_coverage` and
  `request_only: true`, nobody covers the address yet. Show the times as "request a time",
  and booking will create a dispatch request instead of a booking.

## 5. Book

```bash
curl -X POST https://YOUR-CORESWIFT-HOST/v1/bookings \
  -H "Authorization: Bearer $KEY" -H "Content-Type: application/json" \
  -H "Idempotency-Key: order-1042" \
  -d '{
    "calendar_id": "cal_42",
    "starts_at": "2027-01-05T14:00:00Z",
    "service_id": "svc_1",
    "customer": { "name": "Lee Park", "email": "lee@example.com", "phone": "+13055550100" },
    "location": { "address": "12 Ocean Dr, Miami Beach, FL", "zip": "33139", "state": "FL" },
    "notes": "Gate code at the door"
  }'
```

What each calendar type needs:
- Appointment: `starts_at` (else `"starts_at is required"`).
- Ad slots / capacity: `slot_id` (else `"slot_id is required"`), plus `seats` (default 1) and
  `attendees` if the calendar asks for names.
- Date range: `start_date` and `end_date` (else `"start_date and end_date are required"`). The
  range must be 1–366 days.

Repeating visit (appointment calendars): add

```json
"recurrence": { "frequency": "weekly", "every": 1, "count": 8 }
```

`frequency` is `weekly`, `monthly_date` (same date each month) or `monthly_weekday` (for example,
the 2nd Tuesday). Send `count` or `until` (`"2027-06-30"`). Visits keep the customer's local time
(send `tz`).

Answers:

```json
{ "result": "booked", "booking": { "id": "bk_981", "status": "booked", "starts_at": "…", "ends_at": "…",
  "staff_ids": ["stf_…"], "contact_id": "…", "price_cents": 6500, "source": "api:…" } }
```
```json
{ "result": "series", "series": { "id": "…", "booking_ids": ["…"] }, "booked": [ … ], "skipped": [ { "starts_at": "…", "reason": "nobody free" } ] }
```
```json
{ "result": "requested", "request": { "id": "…", "reason": "no_coverage", "status": "open" } }
```

`Idempotency-Key` (or `"idempotency_key"` in the body) makes a retry safe. The same key returns
the first answer and doesn't book twice.

Errors are JSON, as `{ "error": "…", "code": "…" }`:

| Status | code | Meaning |
|---|---|---|
| 401 | unauthorized | Missing, wrong or revoked key |
| 403 | forbidden / feature_off | Key lacks the scope, or the feature is switched off |
| 404 | not_found | No such calendar, slot or booking on this account |
| 409 | conflict | The time, slot or staff member was just taken (pick another) |
| 422 | invalid_request | Missing or bad field. The message says which. |
| 429 | rate_limited | Slow down |

## 6. Read, reschedule, cancel

```bash
curl https://YOUR-CORESWIFT-HOST/v1/bookings/bk_981 -H "Authorization: Bearer $KEY"

curl -X POST https://YOUR-CORESWIFT-HOST/v1/bookings/bk_981/reschedule \
  -H "Authorization: Bearer $KEY" -H "Content-Type: application/json" \
  -d '{ "starts_at": "2027-01-06T15:00:00Z" }'          # or start_date/end_date, or slot_id

curl -X POST https://YOUR-CORESWIFT-HOST/v1/bookings/bk_981/cancel -H "Authorization: Bearer $KEY"
```

A reschedule keeps the same staff member when they're free. On a round-robin calendar it moves
the booking to another eligible person when they aren't.

## 7. Webhooks (account owner)

```http
POST /api/calendar-options/webhooks
{ "url": "https://myapp.example.com/coreswift-hook", "events": ["booking.created","booking.rescheduled","booking.cancelled"] }
```

The answer includes `signing_secret` (`whsec_…`) once. Use `"*"` for all events.

Each delivery is a `POST` with JSON:

```json
{ "id": "evt_…", "type": "booking.created", "created_at": "…", "data": { "booking": { … } } }
```

`booking.rescheduled` also carries `data.previous` (the old time, dates, slot and staff).

The headers are `CoreSwift-Event`, `CoreSwift-Delivery` (the delivery id) and
`CoreSwift-Signature: t=<unix seconds>,v1=<hex>`. To check one:

```js
// Node
const [t, v1] = header.split(',').map(p => p.split('=')[1]);
const expected = crypto.createHmac('sha256', SECRET).update(`${t}.${rawBody}`).digest('hex');
const ok = crypto.timingSafeEqual(Buffer.from(v1), Buffer.from(expected)) && Math.abs(Date.now()/1000 - t) < 300;
```

Answer with any `2xx` within 10 seconds. Otherwise CoreSwift tries again after 1 min, 5 min,
30 min, 2 h, 6 h, 12 h and 24 h, then stops. Use `CoreSwift-Delivery` to ignore repeats.

URLs must be `https://` on a public address. Private and internal addresses, and URLs with a
user name or password, are refused. Up to 20 URLs per account.

Owner tools:
- `GET /api/calendar-options/webhooks`
- `PUT /api/calendar-options/webhooks/{id}` to change the URL, events or on/off.
- `DELETE /api/calendar-options/webhooks/{id}`
- `POST /api/calendar-options/webhooks/{id}/test` sends one `ping` now.
- `GET /api/calendar-options/webhooks/{id}/deliveries` shows the log: status, attempts, last
  answer, last error.
- `POST /api/calendar-options/webhook-deliveries/{id}/retry`

## 8. Calendar feed (iCal)

```http
POST /api/calendar-options/feeds
{ "type": "calendar", "calendar_id": "cal_42" }        // or { "type": "staff", "staff_id": "stf_…" }
```
```json
{ "feed": { "id": "…" }, "path": "/api/ical/csfeed_…ics" }
```

Put CoreSwift's address in front of `path` and add it in Google Calendar ("From URL") or Apple
Calendar ("New Calendar Subscription"). The feed covers the last 30 days and the next year, and
is read-only. Anyone with the link can see those bookings. If a link leaks, revoke it with
`POST /api/calendar-options/feeds/{id}/revoke` and make a new one.

## Owner setup routes (signed in to CoreSwift)

| Route | What |
|---|---|
| `GET /api/calendar-options/features` | Which features are on |
| `GET/PUT /api/calendar-options/calendars/{id}/options` | Assignment mode and strategy, staff picking, service menu, recurring, seats, territory and fallback, step, hold minutes |
| `GET/POST /api/calendar-options/calendars/{id}/staff` | List or add staff and subcontractors (name, `tz`, `weekly_hours`, `service_areas`, `priority`) |
| `PUT/DELETE /api/calendar-options/calendars/{id}/staff/{staff_id}` | Change priority or on/off on this calendar, or remove from it |
| `GET /api/calendar-options/staff`, `PUT /api/calendar-options/staff/{staff_id}` | Everyone on the account; edit one person |
| `GET/POST /api/calendar-options/calendars/{id}/services`, `PUT/DELETE …/services/{svc}` | Service menu |
| `POST /api/calendar-options/calendars/{id}/availability` | Owner preview (shows staff names) |
| `POST /api/calendar-options/calendars/{id}/bookings` | Owner booking. Can set `staff_id` to anyone on the account. |
| `GET /api/calendar-options/bookings/{id}`, `POST …/reschedule`, `POST …/cancel` | Manage a booking |
| `GET /api/calendar-options/series/{id}`, `POST …/cancel` | A repeating series (cancel frees future visits) |
| `GET /api/calendar-options/calendars/{id}/dispatch?all=true` | Dispatch queue (open requests by default) |
| `POST /api/calendar-options/dispatch/{id}/assign` | `{ "staff_id": "…", "starts_at": "…" }` books it to that person, still protected from double booking |
| `POST /api/calendar-options/dispatch/{id}/close` | Close without booking |

Service area examples for a staff member:

```json
"service_areas": [
  { "type": "zips", "zips": ["33139", "331*"] },
  { "type": "radius", "lat": 26.1224, "lon": -80.1373, "miles": 25 },
  { "type": "states", "states": ["GA", "SC"] },
  { "type": "counties", "counties": [ { "state": "FL", "county": "Orange" } ] },
  { "type": "nationwide" }
]
```

Weekly hours (in the staff member's own `tz`):

```json
"tz": "America/Los_Angeles",
"weekly_hours": { "mon": [ { "start": "08:00", "end": "12:00" }, { "start": "13:00", "end": "17:00" } ], "sat": [] }
```

## Booking page routes (no sign-in)

`GET /api/booking/{calendar_id}/setup`, `POST /api/booking/{calendar_id}/availability`, and
`POST /api/booking/{calendar_id}/book` take the same fields as `/v1` above.
