# CoreSwift Calendar MCP server

This lets an AI agent (Claude, Hermes, Agent Hub agents, or any MCP client) read availability
and book on a CoreSwift account's calendars. Bookings made through it match or create the CRM
contact and run the account's automations, just like the booking page.

- **Address:** `https://YOUR-CORESWIFT-HOST/api/calendar-options/mcp`
- **Transport:** streamable HTTP. Each JSON-RPC request is a `POST` and the answer is JSON.
  There is no server push.
- **Sign-in:** an account API key in the header, `Authorization: Bearer cswk_...`. It's the same
  key used for the `/v1` API (see API.md).
- **Protocol versions:** 2025-11-25, 2025-06-18 (the default) and 2025-03-26.

## 1. Make a key for the agent

In CoreSwift (signed in as the account owner):

```http
POST /api/calendar-options/api-keys
{ "name": "Hermes booking agent", "scopes": ["read", "book"] }
```

Copy `key` from the answer. It's shown once.

| Scopes | The agent can |
|---|---|
| `["read"]` | List calendars, see what a booking needs, read availability and bookings. It can't change anything, and the booking tools don't even appear in its tool list. |
| `["read", "book"]` | All of the above, plus create, reschedule and cancel bookings. |

Use one key per agent, so any one of them can be shut off with
`POST /api/calendar-options/api-keys/{id}/revoke`. Each key gets 120 calls a minute.

## 2. Connect the agent

**Claude (Claude Code):**

```bash
claude mcp add --transport http coreswift-calendar https://YOUR-CORESWIFT-HOST/api/calendar-options/mcp \
  --header "Authorization: Bearer cswk_..."
```

**Claude Desktop or any client that takes a JSON config:**

```json
{
  "mcpServers": {
    "coreswift-calendar": {
      "type": "http",
      "url": "https://YOUR-CORESWIFT-HOST/api/calendar-options/mcp",
      "headers": { "Authorization": "Bearer cswk_..." }
    }
  }
}
```

**Hermes / Agent Hub agents:** add an MCP server of type streamable HTTP with the same URL and
the `Authorization` header. If a client can only start local (stdio) servers, bridge it with a
proxy such as `mcp-remote`:
`npx mcp-remote https://YOUR-CORESWIFT-HOST/api/calendar-options/mcp --header "Authorization: Bearer cswk_..."`.

Keep the key in the agent's secret settings, not in a prompt.

## 3. Tools

| Tool | Scope | What it does |
|---|---|---|
| `list_calendars` | read | The account's calendars: id, name, type (`appointment`, `inventory` = ad/capacity slots, `date_range`), time zone. |
| `get_calendar` | read | What a booking needs: services (length, price), `service_required`, `location_required`, staff the customer may pick, repeat options, seat limits. |
| `get_availability` | read | Open `times` (appointment), `dates` (date range) or `slots` (inventory). It routes by the customer's location when the calendar uses service areas. At most 100 entries; narrow `from`/`to` for more. |
| `create_booking` | book | Books it. Appointment needs `starts_at`; inventory needs `slot_id` (+ `seats`); date range needs `start_date` + `end_date`. Add `recurrence` for repeating visits, and `idempotency_key` so retries are safe. |
| `get_booking` | read | One booking. |
| `list_bookings` | read | Bookings on a calendar between `from` and `to` (default: the next 14 days). |
| `reschedule_booking` | book | Moves a booking (`starts_at`, or `start_date`/`end_date`, or `slot_id`). |
| `cancel_booking` | book | Cancels and frees the time. |

Booking, moving and cancelling reach real customers. The server's instructions and the tool
descriptions tell the agent to confirm details with the person first. Agents that act alone
should get a `read`-only key until you're ready for them to book.

## 4. Example calls

Raw JSON-RPC, for testing with curl:

```bash
H='-H "Authorization: Bearer cswk_..." -H "Content-Type: application/json" -H "Accept: application/json, text/event-stream"'

# handshake
curl -s https://YOUR-CORESWIFT-HOST/api/calendar-options/mcp $H -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}'
curl -s https://YOUR-CORESWIFT-HOST/api/calendar-options/mcp $H -d '{"jsonrpc":"2.0","method":"notifications/initialized"}'   # 202, no body

# tools available to this key
curl -s https://YOUR-CORESWIFT-HOST/api/calendar-options/mcp $H -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'
```

Availability for a customer in Miami, shown in their time zone:

```json
{ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
  "params": { "name": "get_availability",
    "arguments": { "calendar_id": "cal_42", "service_id": "svc_1", "days": 7, "tz": "America/New_York",
                   "location": { "zip": "33139", "state": "FL" } } } }
```

Book it:

```json
{ "jsonrpc": "2.0", "id": 4, "method": "tools/call",
  "params": { "name": "create_booking",
    "arguments": { "calendar_id": "cal_42", "service_id": "svc_1", "starts_at": "2027-01-05T14:00:00Z",
                   "customer": { "name": "Lee Park", "email": "lee@example.com" },
                   "location": { "zip": "33139", "state": "FL", "address": "12 Ocean Dr" },
                   "idempotency_key": "lead-8812" } } }
```

Weekly visit for 8 weeks:

```json
{ "name": "create_booking",
  "arguments": { "calendar_id": "cal_pool", "starts_at": "2027-01-05T15:00:00Z", "tz": "America/New_York",
                 "recurrence": { "frequency": "weekly", "every": 1, "count": 8 },
                 "customer": { "name": "Ana", "phone": "+13055550123" }, "location": { "zip": "33139" } } }
```

Three seats on a class slot:

```json
{ "name": "create_booking",
  "arguments": { "calendar_id": "cal_class", "slot_id": "slot_77", "seats": 3, "customer": { "email": "fam@example.com" } } }
```

## 5. What comes back

A successful tool call returns the result as JSON text in `content[0].text`. The same object
is in `structuredContent`:

```json
{ "content": [ { "type": "text", "text": "{ \"result\": \"booked\", \"booking\": { ... } }" } ],
  "structuredContent": { "result": "booked", "booking": { "id": "bk_981", "staff_ids": ["stf_..."], "price_cents": 6500 } },
  "isError": false }
```

`result` is one of:
- `booked`
- `series` (a repeating visit: lists `booked` and `skipped` visits)
- `requested` (nobody covers the address, so it went to the manual dispatch queue and nobody is
  booked yet)

Problems come back as tool errors (`isError: true`) with a plain message the agent can act on,
for example `starts_at is required`, `that time was just taken, please pick another`,
`location is required for this calendar: send at least a zip code`, or
`this API key doesn't have the book scope`. A missing or revoked key gets HTTP 401 before any
tool runs.

## 6. Switch

The MCP server is on by default. Set `CALENDAR_FEATURE_MCP=off` to turn it off. It's also off
when API keys are switched off (`CALENDAR_FEATURE_API_KEYS=off`).
