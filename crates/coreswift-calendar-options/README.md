# coreswift-calendar-options

This is a Rust add-on for the CoreSwift calendar. It keeps the three calendar types (Appointment,
Ad slots / capacity, Date range) and adds these on top:

- **Round robin**: rotate across staff, or go to whoever is free.
- **Collective**: offer a time only when everyone required is free.
- **Recurring**: book a weekly or monthly visit once and repeat it.
- **Service menu**: several services per calendar, each with its own length, price and buffers.
- **Group seats**: one booking can take several seats on a capacity slot.
- **Service-area routing**: route countrywide subcontractors by zip, radius, state or county,
  with each person's own hours and time zone, and a manual dispatch queue when nobody covers
  the address.
- **Connect your own app**: account API keys, a `/v1` booking API, signed webhooks and iCal
  feeds.
- **MCP server** at `/api/calendar-options/mcp`, so agents can book with the same keys and scopes.

Everything is on by default. Calendars with no staff and no services behave as they do today.

- INSTALL.md: steps for the developer bot (back up first, migrations, the one trait to implement,
  routes to mount).
- API.md: routes with example requests, for customers connecting their own apps.
- MCP.md: how agents connect, the tool list, example calls and key scopes.

```bash
cargo test                       # 56 tests, offline
cargo test --features postgres   # also builds the Postgres store (its test needs CALENDAR_TEST_DATABASE_URL)
```
