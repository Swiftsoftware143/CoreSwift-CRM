# CoreSwift CRM — Admin Guide

> **STATUS — this Markdown file is NOT the source of the served admin guide (kanban t_f5e658bd).**
> The page readers see is the authored `public/admin-guide.html` (committed, deployed to the
> marketing root and the admin vhost). This file used to be rendered into that page by
> `scripts/cs-guides-build.py`, and that render was destructive: it deleted the authored
> "Email branding" and "Tag → free account" sections, reverted the runtime facts to systemd-era text
> and republished internal server paths. The publisher no longer reads or writes this file — it
> refreshes only the plan-gating catalogue table inside the authored page.
> This is an INTERNAL runbook. It carries internal-only detail and some of its runtime facts
> (systemd unit, `swift-postgres-1`, `/opt/swift/coreswift`) are OUT OF DATE — do not publish it and
> do not re-wire it as the page's source. `scripts/cs-guides-drift-guard.py` fails if the served page
> drifts from the live catalogue or if that internal-path signature comes back.

## Console navigation — Workspace mode and Admin mode

2026-12-15 fleet rule. The admin console sidebar is a mode switcher: a platform administrator gets
a [ My Workspace ] | [ Admin ] segmented toggle at the top of the sidebar; a regular account never
sees the toggle (nor any admin entry) and every admin route still refuses that account server-side
(4xx).

- **My Workspace** — flat list, three labelled sections, no accordion: *Overview (daily)*, *Workspace
  & Brand*, *Developer & Account*. Profile lives in the avatar menu, not the nav. Source of truth:
  `www-admin/modules/core.js` (`WORKSPACE_MENU`).
- **Admin** — accordion of the pillars CoreSwift has entries for (`ADMIN_PILLARS`): Overview & Ops;
  Campaigns & Engagement; Audience & Comms; Tenants & Billing; System & Support. Collapsed by
  default, the pillar holding the open screen is open, one open at a time. A pillar with no entries
  is NOT listed and `renderSidebar` skips any pillar whose `items` array is empty — no empty
  accordion, no explanatory note, no coming-soon line. There is no Loyalty & Rewards pillar and no
  platform loyalty/rewards settings in CoreSwift: programmes run in IncentiveSwift, connected per
  workspace from My Workspace → Integration Center (`src/native_apps/connectors/incentiveswift.rs`).
  There is no admin Webhooks screen either (webhooks are workspace-scoped; the tenant console owns
  that tab).
- **Integration Center** (`www-admin/modules/integrations.js`) — catalogue grid over
  `available_providers` (migration 302 added `category` + `signup_url`): header + subtitle, live
  "N connected" count, category filter, provider cards with "Sign up at LINK" where known and
  Connect; Connect opens the config form in place (labelled fields, Save / Cancel, Test where
  supported: payment processors + capture apps). Coming-soon rows are hidden. Backend:
  `GET /api/available-providers` (`src/provider_keys/handlers.rs`) now returns `category` and
  `signup_url`.

Both served guides were updated in the same commit (`public/`, `www-admin/` or `www-app/coreswift/`,
`www-mail/coreswift/` copies are byte-identical).

## System Overview

CoreSwift CRM is the central CRM and automation platform. It manages contacts, deals, pipelines, campaigns, and email sequences with full template-based email delivery.

## Quick Reference

- **Backend:** Rust (Axum) @ port 8084, systemd unit `coreswift-crm`
- **Database:** PostgreSQL (docker: swift-postgres-1) — `coreswift` database
- **Admin Web App:** `/var/www/coreswiftcrm/` served by nginx
- **Repo:** `/opt/swift/coreswift/`

## Email Templates (New)

All transactional emails use database-stored templates in the `email_templates` table. Templates support `{{variable}}` placeholders for dynamic content.

### Template Types

| Type | When Used | Available Merge Fields |
|---|---|---|
| `welcome` | Account creation (no password is ever mailed — the link chooses it) | `{{name}}`, `{{email}}`, `{{link}}`, `{{app_url}}` |
| `account_claim` | Sign-up / invite / operator-added login: the single-use set-password link | `{{name}}`, `{{link}}`, `{{token}}`, `{{app_url}}` |
| `purchase_confirmed` | Successful payment | `{{name}}`, `{{plan_name}}`, `{{app_url}}` |
| `password_reset` | Password reset request | `{{name}}`, `{{token}}`, `{{app_url}}` |

### API Endpoints

| Method | Path | Description |
|---|---|---|
| GET | `/api/email-templates` | List all templates (with pagination + template_type filter) |
| POST | `/api/email-templates` | Create a new template |
| GET | `/api/email-templates/:id` | Get a single template |
| PUT | `/api/email-templates/:id` | Update a template (partial fields) |
| DELETE | `/api/email-templates/:id` | Delete a template |
| GET | `/api/email-templates/merge-fields` | List available merge fields by type |

### Template Fields

- **name** — human-readable label (e.g. "Welcome Email")
- **template_type** — one of `welcome`, `account_claim`, `purchase_confirmed`, `password_reset` (never put a password in a template: sign-up and invites carry a single-use `{{link}}`)
- **subject** — email subject line (supports `{{variable}}` interpolation)
- **body** — plain text body (supports `{{variable}}` interpolation)
- **html_body** — HTML body (supports `{{variable}}` interpolation)
- **is_html** — if true, uses `html_body`; otherwise plain `body`
- **is_default** — if true, this template serves as the fallback for its type

### How It Works

1. When a flow triggers (e.g. forgot password, registration, billing), it calls `send_template_email()` with the template type and variable map
2. The system looks up a matching DB template — tenant-specific first, then fallback to `is_default = true`
3. If no DB template exists, a hardcoded inline template is used
4. The rendered email is queued to `outbound_messages` for async delivery
5. A background worker picks up queued messages and sends via SMTP

### Admin UI

The admin interface includes a dedicated Email Templates page with:
- List view showing all templates with type badges
- Modal editor with subject, body, HTML body fields
- Merge field menu button to insert `{{variable}}` placeholders
- HTML/TEXT toggle between body modes
- Create / Edit / Delete actions
- Type filter to find specific templates

### Default Templates (Seeded)

Three default templates are seeded on first migration:
- **Welcome Email** — sent on account creation (includes credentials, next steps)
- **Purchase Confirmation** — sent on successful payment receipt
- **Password Reset** — sent with reset token and link

## MultiDirectory Integration (Booking Slots)

CoreSwift powers the **Booking CTA slot** on MultiDirectory business listing pages.

**Flow:**
1. Business owner enables Booking integration in their MultiDirectory dashboard (Integrations tab)
2. They select a CTA label from a controlled dropdown: "Book Appointment", "Schedule a Consultation", "Book Now", "Reserve a Table", "Claim Your Slot", "Book a Tour"
3. The CTA button renders on the business's public listing page
4. Clicking opens CoreSwift's booking widget/modal (inline date picker + time slot selection)
5. Booking data flows into CoreSwift's contact and deal tracking pipelines

**Controlled vocabulary only** — business owners cannot type custom CTA text. This keeps directory branding consistent.

## Route Mapping

| Frontend Page | Route | Methods |
|---|---|---|
| Dashboard | `/api/dashboard/stats` | GET |
| Contacts | `/api/contacts` | GET, POST |
| Companies | `/api/companies` | GET, POST |
| Deals | `/api/pipelines/:pipeline_id/opportunities` | GET, POST |
| Campaigns | `/api/campaigns` | GET, POST |
| Email Templates | `/api/email-templates` | GET, POST |
| Message Templates | `/api/comms/templates` | GET, POST |
| Plans | `/api/billing/plans` | GET, POST |
| Account plan (operator) | `/api/admin/tenants/:id/plan` | PUT |
| Audit | `/api/audit` | GET |

## Monitoring & Logs

- Service logs: `journalctl -u coreswift-crm -n 100 --no-pager`
- Health check: `curl http://localhost:8084/api/health`
- Database: `docker exec -it swift-postgres-1 psql -U swift -d coreswift`

## Affiliate Products & Commissions

CoreSwift does **not** push its plans to FunnelSwift. The commissionable product catalogue lives in FunnelSwift's `affiliate_products` table and is owned there — FunnelSwift's own plan-derived products, plus one platform-wide entry per sibling service (for example `CoreSwift Free`, `source_app = 'coreswift'`), each with its own price and commission rate. Nothing in this app writes to that table, so creating, renaming or deleting a plan here does not change the affiliate portal's catalogue. Products are managed in the FunnelSwift admin (**Affiliate Products**), which is the source of truth for what an affiliate can promote.

What CoreSwift *does* report is the commission trigger: when a tenant's subscription moves onto a **paid** plan, `src/billing/handlers.rs` posts the account owner's email, the plan name and its price to FunnelSwift, fire-and-forget inside a `tokio::spawn` so billing is never delayed:

| Event | Call |
|-------|------|
| Tenant moves to a paid plan | `POST {FUNNELSWIFT_URL}/api/v1/internal/affiliate/upgrade-event`, with the shared `x-internal-key` header |

FunnelSwift matches that email back to the affiliate lead, credits the commission against the product whose `source_app` is `coreswift`, and ignores a repeat of the same event id, so nothing is credited twice. Attribution is by the email address the referred business signed up with, and only a move onto a **paid** plan counts. See "Conversion Tracking" in the user guide for the full chain.

**Environment variables:** `FUNNELSWIFT_URL` (default `http://localhost:8080`) and `INTERNAL_SYNC_KEY` — the shared `x-internal-key` value the receiver checks. If `FUNNELSWIFT_URL` is empty, or the tenant has no owner email, the call is skipped and the rest of the app is unaffected.

CoreSwift carries **no** affiliate system of its own (kanban t_3d81b041): the duplicate local affiliate routes, the CRM-side profile / payout / product-board code, the plan flag that gated them and the hub actions that exposed them to integrator webhook tokens were all retired, so the FunnelSwift programme above is the only affiliate system in the fleet. The duplicate, orphaned schema went with them: migration `108_retire_dead_affiliate_schema.sql` (applied 2026-10-02) **dropped those tables from this app's database** — none of them exists here any more, verified live with `to_regclass()`, and nothing in the app reads or writes them. The commissionable catalogue the paragraph above describes is FunnelSwift's, in FunnelSwift's database, and is untouched by this app.

## Private Email — Admin Controls

### Overview

As `agency_admin` or `owner`, you can override email limits per tenant beyond what their plan allows. This is useful for giving specific tenants extra domains, more mailboxes, or higher alias limits without changing their plan.

### Tenant Email Limits API

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/api/v1/private-email/admin/limits` | GET | List all tenants that have custom email limit overrides |
| `/api/v1/private-email/admin/limits/:tenant_id` | GET | View a tenant's plan defaults, your overrides, and effective limits |
| `/api/v1/private-email/admin/limits/:tenant_id` | PATCH | Set custom email limits for a tenant (upsert — creates or updates) |

**All admin routes require `agency_admin` or `owner` role.** Requests with other roles receive a 403 Forbidden.

### Setting Limits (PATCH `/api/v1/private-email/admin/limits/:tenant_id`)

Send a JSON body with any combination of fields you want to override:

```json
{
  "max_domains": 5,
  "max_mailboxes": 50,
  "max_aliases_per_mailbox": null
}
```

**Rules:**
- Set a number to override the plan default with your value
- Set `null` (or omit the field entirely) to fall back to what the tenant's plan provides
- All three fields are optional — only send what you want to change
- Values are upserted: if an override row doesn't exist for the tenant, one is created; if it does, the specified fields are updated while unspecified fields keep their current values

### Reading Limits (GET `/api/v1/private-email/admin/limits/:tenant_id`)

Example response:

```json
{
  "tenant_id": "550e8400-e29b-41d4-a716-446655440000",
  "plan_defaults": {
    "private_email": true,
    "max_domains": 3,
    "max_mailboxes": 10,
    "max_aliases_per_mailbox": 5,
    "catch_all_enabled": false
  },
  "overrides": {
    "id": "660e8400-e29b-41d4-a716-446655440001",
    "tenant_id": "550e8400-e29b-41d4-a716-446655440000",
    "max_domains": null,
    "max_mailboxes": 20,
    "max_aliases_per_mailbox": null,
    "created_at": "2026-07-01T00:00:00Z",
    "updated_at": "2026-07-15T00:00:00Z"
  },
  "effective_max_domains": 3,
  "effective_max_mailboxes": 20,
  "effective_max_aliases_per_mailbox": 5
}
```

**Field meanings:**
- `plan_defaults` — what the tenant's purchased plan provides (from the `plans.features` JSON column)
- `overrides` — the full override row you've set for this tenant (null if no overrides exist)
- `effective_*` — what's actually enforced: your override wins if set, otherwise the plan default

### Listing All Overrides (GET `/api/v1/private-email/admin/limits`)

Returns an array of all `tenant_email_limits` rows, sorted by newest first. Only returns tenants that have at least one override set.

### How Enforcement Works

When a tenant tries to add a domain or create a mailbox, the system checks in this order:

1. **Admin override first** — looks up the `tenant_email_limits` table for a row matching the tenant
2. **Plan defaults fallback** — if no override exists for a given field (or it's `null`), the tenant's plan features JSON is used
3. **Hard block on limit** — if the tenant has hit the effective limit, they receive a clear error message:
   - Domain limit: `"Domain limit reached (X/Y)"`
   - Mailbox limit: `"Mailbox limit reached (X/Y)"`
4. **Feature disabled** — if `private_email: false` in the plan features, the tenant gets `"Private Email not available on your plan"` for any operation

### Removing Overrides

To remove an override and let a tenant revert to their plan defaults, PATCH with `null` for all fields:

```json
{
  "max_domains": null,
  "max_mailboxes": null,
  "max_aliases_per_mailbox": null
}
```

The override row remains but all fields are null, meaning the plan defaults apply for every limit.

## System Email (Platform Mail Transport)

Where: **Admin console → Platform Email → System Email** (`admin.coreswiftcrm.com`).

This is the mail transport CoreSwift itself sends through — the provider and credential used by every
workspace that has NOT configured its own sending identity. Until this panel existed the credential
lived only in the container environment (`EMAIL_API_URL` / `EMAIL_API_KEY` / `EMAIL_FROM`), so it could
not be seen or rotated without a shell edit of `/etc/swift/env/coreswift.env` plus a container
recreate. It is now stored in the `admin_settings` row keyed `email` and edited from the panel.

### What the panel shows

- **Status** — configured, or not configured at all.
- **Carried by** — `database` (the credential saved here), `environment` (the server variables), or
  `database+environment` (the row is filled in part and the environment completes it).
- **Sending domain / From** — what a receiver will see.
- **Server environment** — whether `EMAIL_API_URL` and `EMAIL_API_KEY` are present (presence only,
  never values).

### What the panel edits

| Field | Meaning |
|---|---|
| Provider | The platform transport CoreSwift carries (`mailgun`) |
| Send endpoint (api_url) | Full send endpoint, e.g. `https://api.mailgun.net/v3/mg.example.com/messages`. Empty = use `EMAIL_API_URL` |
| From name | Display name on the message |
| From address | Must be an address on the sending domain, or receivers reject the message |
| API key | The provider credential. Leave the dots to keep the stored key; clear the field to remove it |

Buttons: **Save credential**, **Send test email** (a real send, recorded in the Communications Log
with the provider's own answer), **Use server environment** (removes the saved credential so the
`EMAIL_*` variables carry mail again).

### Resolution order

1. the field in the `admin_settings` row keyed `email`;
2. the `EMAIL_*` variable for **that same field**;
3. nothing — which is reported as *not configured*.

The order is per field, so a half-filled row still sends (a rotated key with no endpoint of its own
rides on `EMAIL_API_URL`), and an empty row is not "broken" — it means the environment carries mail.

### API

| Method | Route | Purpose |
|---|---|---|
| GET | `/api/admin/email-config` | Masked transport: status, which store carries it, key length — never the key |
| PUT | `/api/admin/email-config` | Save provider / api_url / api_key / from_address / from_name |
| DELETE | `/api/admin/email-config` | Remove the saved credential, return to `EMAIL_*` |
| POST | `/api/admin/email-config/test` | Send one real message through the platform transport |

All four are platform-admin only. The credential is sealed at rest with the app's `enc:v1:` envelope
(the same one `provider_keys` uses, under a scope of its own), so a database dump yields no usable
key, and no read route returns the key or a digest of it.

## Native app connectors — who may connect what

Two doors write `app_connections`, and both apply **one** rule (written on
`native_apps::connectors::connect_refusal`):

* the **Integration Center** — `POST /api/native/apps/{slug}/connect`, signed in;
* the **automation webhook** — `POST /api/webhook/{token}/native.connect`, token only.

| Connector `access_level` | Integration Center | Automation webhook |
|---|---|---|
| `admin_tenant` — the workspace's own apps (FunnelSwift, WorkflowSwift, MissedCall Respondr, IncentiveSwift) | any signed-in member | allowed |
| `admin` — platform-operator tooling (AdaSwift, Multi-Directory) | an account admin (`owner` / `account_owner` / `admin` / `agency_admin`) | **refused** — 400, *"… is available to the platform operator only — connect it from the Integration Center while signed in as an account admin."* |

Why the webhook side is the one refused: an `automation_webhooks` row names a **workspace**, never a
person (it carries `tenant_id`, a name, the token and an action allow-list — no author), so a token
cannot prove an account admin and is treated as the workspace's least-privileged member. AdaSwift and
Multi-Directory are driven with a **platform-held** AdaSwift admin bearer token, so a tenant token
must never be able to make the platform store or send one. The refusal happens **before** the
connection test, so no credential leaves the box on that leg. Connecting a new app is not affected:
an account admin does it from the console.

Either door also only writes `connected` after a live connection test it actually ran, so the badge
on the Integration Center can never be an untested claim.

## Deployment

```bash
cd /opt/swift/coreswift
export CARGO_BUILD_JOBS=1
cargo build --release
systemctl restart coreswift-crm
```

## Plans & Feature Access

Every feature the admin can switch on/off per plan (source of truth: the module registry in the database — `modules` / `module_features`, the switches `GET /api/admin/modules` renders):

| Flag | Feature | Module | Notes |
|---|---|---|---|
| `campaigns` | Campaigns | campaigns | Sequenced email campaigns |
| `automation` | Automations | automation | Trigger/action engine |
| `checklists` | Checklists | checklists | Onboarding/process checklists |
| `ai_enabled` | AI scoring & helpers | ai_enabled | Lead scoring and AI helpers |
| `tickets` | Support tickets | tickets | In-house ticketing + email-to-ticket |
| `native_apps` | Native app connectors | native_apps | FunnelSwift, ADASwift, MissedCall, WorkflowSwift, Multi-Directory |
| `telnyx` | SMS & voice (Telnyx) | telnyx | SMS, number management, call tracking |
| `round_robin` | Round-robin routing | round_robin | Fair lead distribution across a team |
| `events` | Event system | events | Internal event bus |
| `monitoring` | Monitoring & health | monitoring | Account health scoring and thresholds |
| `bookings` | Bookings & scheduling | bookings | Calendar booking pages |
| `google_calendar` | Google Calendar sync | google_calendar | Two-way calendar sync |
| `api_access` | API access | api_access | Per-tenant API keys |
| `webhooks` | Webhooks | webhooks | Outbound webhook delivery |
| `integrations` | Integrations | integrations | n8n and third-party integrations |
| `provider_keys` | Provider keys | provider_keys | Bring-your-own provider credentials |
| `support_widgets` | Support widgets | support_widgets | Embeddable support surfaces |
| `tracked_links` | Tracked links | tracked_links | Click tracking links |
| `private_email` | Private mailbox | private_email | Own domain + mailboxes (also has its own limits) |
| `portfolio` | Portfolio sync | portfolio | Cross-tenant portfolio management |
| `account_match` | Account matching | account_match |  |
| `notifications` | Notifications | notifications |  |
| `notifications_in_app` | In-app notifications | notifications |  |
| `notifications_email` | Email notifications | notifications |  |
| `notifications_sms` | SMS notifications | notifications |  |
| `notifications_whatsapp` | WhatsApp notifications | notifications |  |

Behaviour: an explicit per-tenant entry in `tenant_plans.feature_overrides` wins, then the
tenant's **active plan's** assigned modules (`plan_modules` / `plan_module_features`). A flag
that resolves to nothing is **denied** — the module returns **402 Payment Required** — so a
module can no longer ship ungated and a renamed key can no longer silently stop enforcing.
Toggle them per plan in the admin console. The one tolerance left — and the console now says it out
loud instead of leaving it to be inferred: **a workspace with no plan row at all is granted EVERY
module** (the resolver answers `source = no_plan` and the gate lets it through), and none of its
numeric ceilings apply. It is not on the free tier; it is on the unlimited one. The account card in
**Modules & Plans → Per-tenant plan & overrides** prints `no plan row — all modules allowed` with the
denied list empty, and **Assign plan** on that same card (or `PUT /api/admin/tenants/:id/plan`) ends
the state — one press, and that press is the only way it ends. Measured 2026-10-02: 14 of the 17
workspaces on this deployment were in it, and all of them are operator-owned or minted by an ingest
arm, never a signup. That state is now a **FIXED population**: every creation path seats the platform
default (`free`) in the same transaction as the tenant insert, so no route can mint a new row-less
workspace — five did not before (the two cross-app ingest sinks, the portfolio internal sync,
`POST /api/account` and the admin portfolio-sync; kanban t_6f225dd4). The workspaces above are the
ones already in it, and **Assign plan** is what ends each of them.

### Putting an account on a plan (operator action)

Assigning a plan is an **operator** action, not a tenant self-service one. `POST` / `PATCH
/api/billing/subscription` are both platform-gated **and both take the tenant from the caller's own
token**, so they can only ever write the operator's own workspace — and `POST` additionally answers
**409** for any account that already holds a row, which every signup writes. The instrument that
acts on a **target** account is:

| Route | Method | Who | What it does |
|---|---|---|---|
| `/api/admin/tenants/:id/plan` | `PUT` | platform admin only | Puts the account in the path on a plan, optionally with a billing cycle |

Body — `plan_slug` (preferred: it is unique in `plans`) or `plan_id`, plus an optional
`billing_cycle` of `monthly` or `yearly`. Omitting the cycle keeps the account's current one, and a
first-time assignment defaults to `monthly`.

```json
{ "plan_slug": "starter", "billing_cycle": "monthly" }
```

It works whether or not the account already has a `tenant_plans` row: an existing row is updated,
and an account with **no** row gets one created — `created_row` in the answer says which happened.
Every creation path writes a `free` row as of 2026-10-02, so an account with no row is one minted
before that. The answer echoes the plan and the
cycle the server actually wrote, and every call is recorded in the audit log as
`subscription.plan_assigned`, naming the operator.

In the admin console: **Modules & Plans → Per-tenant plan & overrides** — pick the account, pick the
plan and the cycle, press **Assign plan**. The line under the button prints what the server wrote and
whether the row was created or updated, and the entitlements underneath are re-read.

| Answer | When |
|---|---|
| **200** | written; `created_row` is `true` when the account had no plan row before |
| **403** | the caller is not a platform admin — a tenant `owner`, or a role string such as `agency_admin` whose `users.is_platform_admin` is false |
| **404** | no account with that id |
| **422** | no such active plan, or a `billing_cycle` outside the schema's vocabulary |

What it deliberately does **not** do: it decides no pricing and no plan contents (no `plans`,
`plan_modules` or `plan_module_features` row is touched), it never writes
`tenant_plans.feature_overrides` — the per-account entitlement instrument stays the platform-gated
`POST /api/admin/tenants/:id/overrides` — and it never writes credits. A paid assignment posts the
same affiliate attribution as the subscription writers (see *Affiliate Products & Commissions*).

### Numeric limits (the `limits` module, plus the two on `private_email`)

The same matrix carries the numeric ceilings: one `module_features` row of kind `limit` per quota,
rendered as a **number box** instead of a tick. Clearing the box switches that limit OFF for the plan
— the gate reads that as **0**, i.e. "not available on your plan", and denies with **402**. A
negative number is the unlimited sentinel. An enabled limit with no number has no ceiling. The top
tier (the most expensive active row) grants every one of them.

| Feature key | Module | Ceiling | Read by |
|---|---|---|---|
| `limit_max_widgets` | limits | support widgets per account | `POST /api/widgets` |
| `limit_max_industries` | limits | industry dashboards | `POST /api/industries` |
| `limit_max_contacts` | limits | contacts | `POST /api/contacts`, `POST /api/csv/import/contacts` — the paths where the **workspace's own user** adds a contact. A lead **another app** captured is never refused, on any arm including the external api-key surface (see *Capture over the ceiling* below) |
| `limit_max_users` | limits | active users (`users.is_active`) | `POST /api/auth/register` (accepting an invite) |
| `limit_pipelines` | limits | pipelines | `POST /api/pipelines` |
| `limit_integrations` | limits | connected integrations | `POST /api/integrations` |
| `limit_api_calls_per_day` | limits | authenticated api-key requests per **UTC day** (`GET /api/external/lists`, `POST /api/external/contacts`) | `external_api::resolve_key` — every request that resolves a personal API key |
| `email_domains` | private_email | own sending domains | adding a Private Email domain |
| `email_mailboxes` | private_email | mailboxes | provisioning a mailbox |

A ceiling is checked **only on the route that adds the counted row** — listing, editing and deleting
keep working at the ceiling, so a workspace can always free a slot. The number a customer sees in
`GET /api/auth/me/usage` is the same `COUNT(*)` the gate compares. Note two consequences of the
authored numbers: on **free** a workspace sells **0 connected integrations** (`limit_integrations`)
and **1 active user**, so connecting an integration — or inviting a second member — answers
**402** until the plan changes. Raise those numbers here if that is not the intent.

One ceiling counts a **flow** rather than a collection of rows: `limit_api_calls_per_day` meters the
api-key surface. The count lives in the `api_call_usage` table, one row per workspace per **UTC**
day — the day boundary is the primary key, so the quota resets by itself at 00:00 UTC and there is
no job to run. It is incremented on `GET /api/external/lists` and `POST /api/external/contacts` —
the two endpoints the Integration Centre hands to a spoke app — and **only** there: the console's
own routes are never counted, so a workspace that reaches its daily ceiling keeps full use of the
app and only its API answers **402** until the next UTC day. Both endpoints are metered, so a
client that re-pushes the same lead (which costs no contact) still consumes calls. The number
`GET /api/auth/me/usage` renders as `api_calls_today` is the same row the ceiling is compared
against. A refused call is not counted, and a workspace with no active plan row is not capped.

### Capture over the ceiling — why a lead from another app is never refused

`limit_max_contacts` is a hard stop **only** where the workspace's own user adds a contact: *Add
Contact* in the console and the CSV import. The seven **ingest** arms that accept a lead **another
app has already captured** are deliberately **not** gated:

| Ingest arm | Who feeds it |
|---|---|
| `POST /api/external/contacts` | the **spoke ingest** — the endpoint the Integration Centre hands a sibling app. FunnelSwift (`spawn_lead_push`), ADASwift, WorkflowSwift, IncentiveSwift, MissedCall Respondr and Multi-Directory push the leads they captured here (personal API key) |
| `POST /api/internal/contacts` | Multi-Directory / ZaarHub lead sync (internal key) |
| `POST /api/v1/webhooks/cross-app/tag-sync` | FunnelSwift lead + tag sync (internal key) |
| `POST /api/v1/internal/tag-provision` | FunnelSwift tag provisioning (internal key) — it mints its own workspace per call, so it can never be over a ceiling |
| `POST /inbound/v3/{key_prefix}/contact-sync` | satellite apps pushing surveyed contacts (satellite key) |
| `POST /api/v1/webhooks/mailgun/inbound` | an inbound email to a Private Email mailbox |
| `POST /api/webhook/{token}/contacts.create` | a workspace's own configured webhook (Zapier / n8n) |

The reason is a measurement, not a preference: those callers are **fire-and-forget**. FunnelSwift's
push into the hub is a `tokio::spawn` whose only failure handling is a `warn!` log line
(`src/coreswift.rs`, `spawn_lead_push`) — there is no retry and no queue — so a **402** there does not
upsell. It **silently drops a lead the sibling already captured**, and because the caller never reads
the response, nobody ever sees the refusal.

The external api-key surface (`POST /api/external/contacts`) was listed here as a tenant-facing add
until 2026-10-02 (kanban `t_e2364c41`). Measuring its callers — the six sibling spokes above, with
the fire-and-forget push — and reading this guide's own description of it as *the endpoint the
Integration Centre hands to a spoke app* showed that classification was wrong: a key-holding
workspace could lose every satellite lead it captured, silently, the moment it reached its ceiling.
Its **new-row** arm now behaves like every other ingest arm. A re-delivered lead already resolved to
its row and still does, at any count.

What happens instead: the lead lands, the workspace's count goes **past** its ceiling, and the console
says so. The workspace dropdown prints `Usage: 101/100 contacts ⚠ over plan limit` and the Dashboard
shows an **Over your plan's contact limit** card naming the real numbers. `GET /api/auth/me/usage`
carries the two fields the notice is built from (`contacts_limit` and `contacts_over_limit`), so the
readout a tenant sees and the number the gate enforces can never disagree.

The ceiling still enforces: while the workspace is over, a contact the tenant adds in the console or
by CSV import is refused with **402** `Contact limit reached (n/m). Upgrade your plan for more
contacts.` Reading, editing and deleting contacts keeps working at every count, so a workspace can
always get back under the limit. (Measured on this deployment 2026-10-02: the three workspaces that
hold contacts — 122 / 81 / 78 rows — have no active plan row, so they are uncapped; the only
plan-attached workspaces are Free-plan probes. The ceiling is a live upsell signal on the add paths
and a visible advisory on captures.)

If you would rather the ingest arms refuse as well, that is a product change with a prerequisite:
every sibling app needs a retry queue **before** the refusal can be safe, or captured leads are lost
at the boundary with no error surfaced to anyone.

### Limits that are NOT in the matrix any more

Two of the eleven limit rows have no enforceable quantity behind them and are absent from the
matrix rather than left as a number that does nothing:

| Retired key | Why |
|---|---|
| `limit_storage_gb` | **CoreSwift stores no files, and this is permanent.** No `bytea`/blob column exists anywhere in the schema (the only one is the migration ledger's own checksum), there is no upload or attach endpoint, and the only per-workspace content is CRM rows — measured at **210 bytes per contact** on this box. At each tier's OWN contact ceiling that is ~0.02% of the GB ceiling it was priced against (agency: 50,000 contacts ≈ 10.5 MB against 50 GB), and the whole database — every workspace, 106 tables, indexes and all — is 22 MB, below even the free tier's 0.1 GB. A size source could not fire before the contact cap did, so the key stays retired. `account_health.storage_mb` is declared and written by no code path: do not wire it. |
| `limit_monthly_credits` | duplicate of `plans.monthly_credits`, which the credit engine reads |

`limit_api_calls_per_day` was retired with them in kanban `t_f49e4299` and **re-registered** once
its counter existed (see the table above). The authored numbers survive in plan data
(`plans.features` carries `storage_gb` / `api_calls_per_day`; `plans.monthly_credits` is untouched),
so a retired key comes back the same way once the quantity it counts is measurable.


## Branding (one record per workspace)

A workspace sets its brand in ONE place — **Settings -> Branding** in the console — and every
customer-facing surface reads that one record: the client portal sign-in page, the portal pages, the
public booking page, the customer support portal, transactional email and the signature under every
message. (No invoice document is rendered by this app yet — the client portal's invoices are a later
scope — so the record is ready for one but nothing claims it today.) Before this the brand lived in
six places and each surface read a different one, so a logo set on the email tab left the portal login
blank.

**The canonical store is the `tenants` columns** (migration 234). They won because `tenants` is the
row every consumer already loads, it is exported and backed up, and a typed column can hold a rule a
jsonb blob cannot (`accent_color` is `varchar(7)`, so a free-text colour is unstorable).
<table>
<thead><tr><th>Piece</th><th>Where</th></tr></thead>
<tbody>
<tr><td>`branding_name`, `logo_url`, `accent_color`, `brand_support_name`, `brand_email_from`</td>
<td>the `tenants` row. `branding_name` is the business display name, `logo_url` the pointer to the
logo bytes, `accent_color` the six-digit accent, `brand_support_name` what the desk/portal answers as,
`brand_email_from` the friendly from-name on outbound mail.</td></tr>
<tr><td>`GET|PUT /api/account/branding`</td>
<td>the branded screen's one read and ONE writer of those columns. An omitted field is left alone; an
empty string clears it (NULL). Colour is validated to `#rrggbb` at write AND at render.</td></tr>
<tr><td>the logo BYTES</td><td>`tenant_logos` (migration 116), one row per tenant,
`tenant_id` PK -> `tenants` ON DELETE CASCADE. The container binds only its
binary and `migrations/`, so a run-time file would die on the next restart. The portal's R2 bucket is
for PRIVATE client documents; the logo must be fetchable by a mail client with no credential, which a
private bucket cannot do, so the bytes stay here (see `src/image_store.rs`).</td></tr>
<tr><td>`POST|DELETE /api/account/branding/logo`</td>
<td>authenticated; the workspace id is the JWT `aid`, never the path. The ONLY writers of
`tenants.logo_url` (version-stamped `?v=<epoch>`).</td></tr>
<tr><td>`GET /api/branding/logo/:tenant_id`</td>
<td>**PUBLIC** (in `auth::route_policy::PUBLIC_ROUTES`): a mail client fetches
the `<img src>` with no credential. 404 when the workspace has no logo.</td></tr>
<tr><td>the signature</td><td>`tenant_email_signatures`, one row per workspace — its own store,
**edited** on the Branding screen, not copied into the tenants columns.</td></tr>
<tr><td>the portal address</td><td>`portal_hosts`, one row per workspace — its own store (it also
drives the vhost), **edited** on the Branding screen.</td></tr>
<tr><td>the render hook</td><td>`src/email.rs::queue_outbound_message` — the ONE funnel both
the `email_templates` row and the inline fallback pass through. Binds
`{{brand_name}}`/`{{logo_url}}` per account, prepends the header block to the
HTML part and the brand name to the text part. Additive: no name and no logo renders nothing.</td></tr>
</tbody></table>
<h3>Rules and limits</h3>
<ul>
<li>**One writer per field.** `logo_url` is written only by the logo endpoints;
`branding_name`/`brand_support_name`/`brand_email_from`/`accent_color` only by
`PUT /api/account/branding`. `PATCH /api/account/:id/settings` REFUSES an `email_branding` object, so
a stale panel cannot recreate the second writable copy migration 234 deleted.</li>
<li>**Upload cap:** `image_store::MAX_IMAGE_BYTES` = **2,031,616**
bytes (2 MB minus the multipart envelope). The per-route `DefaultBodyLimit` is inert here —
`body_deadline::body_read_deadline_middleware` reads the body OUTSIDE every route layer, with
axum's own 2 MB default — so the envelope (image + framing) is what has to fit. The picker checks the
same number the server does.</li>
<li>**Magic bytes, never the label.** The stored bytes are sniffed (PNG/JPEG/GIF/WebP;
SVG is refused), and served back with that type pinned and `nosniff`.</li>
<li>**Outbound mail (migration 117):** `outbound_messages.is_html` is set by the
queue, and the Mailgun arm sends an `html` part as well as `text` when it is true.
Measured 2026-10-08: before this, every HTML transactional mail this app sent went out in the
**text** part, which is why the branding header (HTML) could not render in a client.</li>
<li>**Not branded on purpose:** the operator's *Send test email* diagnostic renders
no template and resolves the GLOBAL transport, not a workspace's.</li>
<li>**Deploy:** `bin/deploy-coreswift.sh` (backend) then
`bin/deploy-coreswift-app.sh` (the app and admin consoles).</li>
</ul>

## Client portal — invite, resend, revoke, copy (the Clients screen)

**Console -> Clients & portal** is the operator's door to the client portal. Before it existed the
portal's API (`src/client_portal/mod.rs`) could invite, list files and set the address, and NO screen
called any of it — a tenant had no way to give a client a sign-in.

<table>
<thead><tr><th>Piece</th><th>Where</th></tr></thead>
<tbody>
<tr><td>`GET /api/portal-admin/clients`</td>
<td>the screen's one read: every contact with an email, plus `state`, `expires_at`,
`last_sign_in_at`, the last portal action (what, when, by whom) and a file count; plus `activity`
(the workspace's last 25 portal actions) and `entitled`.</td></tr>
<tr><td>`POST /api/portal-admin/invite {email, send}`</td>
<td>the ONE writer behind **Invite**, **Resend** and **Copy link**. `send:true` emails the link;
`send:false` returns it in the response (`link`) and mails nothing. Both invalidate every
outstanding link for that address first, so a resend can never leave two working credentials.</td></tr>
<tr><td>`POST /api/portal-admin/revoke {email}`</td>
<td>marks the outstanding `portal_login_tokens` row `revoked_at`, and writes a
`portal_access_revocations` row that ends a session the client ALREADY has open.</td></tr>
<tr><td>the credential</td><td>`x-portal-token` request header, never a query string and never a
cookie. The grant is `base64(email).<issued_at>.<hmac>` over `tenant:email:issued_at`; the instant is
inside the signature so a caller cannot age it forward past a revocation.</td></tr>
<tr><td>the state</td><td>derived on every read from `portal_login_tokens`: `active` (a `used_at`
exists — `last_sign_in_at`), `invited` (an unused, unrevoked, unexpired link — `expires_at`),
`expired` (links existed, none live, none used), `not_invited` (none ever). Nothing is stored, so a
row cannot claim a state the tables contradict.</td></tr>
</tbody></table>

<h3>Rules and limits</h3>
<ul>
<li>**Three emailed links per client per rolling hour** (`INVITES_PER_HOUR`). Counted from
`audit_logs` (`entity_type='contact'`, `action in ('portal.invite','portal.resend')`), so the ceiling
and the trail read the same rows. The fourth answers 429 with the wait in minutes and offers Copy
link. `Copy link` is not counted: nothing is sent.</li>
<li>**Every action is audited** through `audit::logger::log_event` — `portal.invite`,
`portal.resend`, `portal.copy_link`, `portal.revoke`, with the address, whether it was emailed, any
send error, and the user id. That is the answer to "did we send it?".</li>
<li>**A mail failure is not a 500.** The link is already minted, so the answer carries
`sent:false`, the `link`, and a sentence telling the operator to copy it. The old door answered 500
and lost the credential.</li>
<li>**A refused address keeps its sentence**: *"That address is not a contact of this workspace, so
there is no portal to invite them to."* (`AppError::NotFound`, the same text the door answered
before this screen existed).</li>
<li>**The feature is the admin's to assign** (`modules.key = 'client_portal'`). `POST
/api/portal-admin/invite` and `/revoke` call `require_entitled` FIRST, so a workspace whose plan was
not given the module — and has no `feature_overrides` grant — is refused server-side with
`UpgradeRequired("The client portal")` however it calls the door. The screen states the same thing in
words instead of hiding the buttons.</li>
<li>**White-label:** the invite goes out as `client_portal_link`, one of
`email::WHITE_LABEL_TEMPLATES`. Its header, logo URL (served from `portal.<domain>/portal/logo`),
from-name and footer are the tenant's; the footer says "{business} invited you to their client
portal". No vendor string on the page, the favicon, the mail or the error pages.</li>
<li>**Tests / proof:** `scripts/portal-clients-acceptance.py` on a scratch tenant (token row, email
content, sign-in, ACTIVE, resend invalidates, revoke ends a live session, non-client sentence, 4th
invite refused).</li>
</ul>

---

## Private Email — the free mailbox and the $1 "Inbox" plan

### What the free tier now includes

Every `free` account may create **one mailbox** on **their own domain** with **their own Mailgun
account** (BYOK, David 2026-11-11). It is fully working — send + receive — for **30 days**, then
**receive-only**. Mail is never deleted at expiry, and the address keeps receiving. This is a trial
of the *sending* permission, not of the mailbox, and it is not a history window.

**The 30-day clock starts when the first mailbox is created on a verified domain, never at signup.**
A customer who spends five days waiting on DNS still gets their full month.

There is deliberately **no CoreSwift-hosted trial address**: nothing is created on our domains and no
mail of a free customer passes through our Mailgun account. A free signup opens the Inbox tab and
gets a three-step setup checklist (add domain + Mailgun key → add the provider's records → create the
inbox). Until step 3 succeeds there is no mailbox and no clock.

### Where the numbers live (no redeploy needed)

All of it is registry data the admin panel already edits, on the `private_email` module:

| `module_features.key` | free | paid plans | meaning |
|---|---|---|---|
| `email_mailboxes` | 1 | 1–50 / unlimited | mailboxes the plan may create |
| `email_domains` | 1 | 1–unlimited | domains the plan may connect |
| `email_sending` | **false** | true | does the PLAN sell sending (the trial grants it per mailbox on Free) |
| `email_trial_days` | 30 | NULL | days of full function on a free mailbox |
| `email_outbound_per_day` | 200 | NULL (unlimited) | fair-use ceiling that protects the sending domain |
| `email_storage_mb` | 5120 | NULL (unlimited) | storage before sending stops (nothing is deleted) |

### The mailbox states

`private_email_boxes.access_mode` is `trial` → `receive_only` → `paid`:

- **trial** — created by a plan that does not sell sending (Free). `trial_ends_at` is the deadline.
- **receive_only** — the sweep ended it. Inbound still delivered; outbound answers **402** with a
  sentence naming both doors ($1 inbox, or CRM upgrade).
- **paid** — the plan sells sending; no clock.

The **send gate reads the plan live** (`email_sending`) *and* the mailbox's `trial_ends_at`, so moving
a workspace onto a paid plan restores sending on the very next request — no job, no redeploy — and a
missed sweep can never leave an upgraded customer unable to send.

### The sweep

`private_email::trial::expire_trials` runs **hourly at :07** and **once at every boot**, idempotent
(`WHERE access_mode = 'trial'`). One **audit row** per transition in `audit_logs`
(`action = 'mailbox.trial_expired'`, entity `private_email_box`). Nothing else is written: no message,
no mailbox, is touched.

### The "Inbox" plan ($1/mo, $10/yr)

`plans.slug = 'inbox'` exists with one mailbox, one domain, unlimited history and sending on — and
**no CRM**: every other module is an explicit `false` row for it, so a CRM-gated route answers the
normal plan refusal (e.g. `Pipeline limit reached (0/0)`).

It ships **`is_active = false`** on purpose: this install has no working payment page on any plan
(see "Giving a plan a working payment page"), so an active $1 plan would render a button that cannot
take money. Paste a real payment link onto the plan, confirm it opens, then `is_active = true` in the
admin panel or a one-line UPDATE — that is the whole launch step.

### How a free account gets its mailbox (BYOK — the setup checklist)

`POST /api/private-email/free-inbox` no longer exists. The only path to a mailbox is the ordinary
one every paid tier uses, driven by a checklist in the Inbox tab:

1. **Domain + credential** — `POST /api/private-email/domains` with the customer's own Mailgun API
   key and webhook signing key. Both are sealed (`secret_box`) and never echoed back.
2. **Records** — `GET /api/private-email/domains/:id/records` returns Mailgun's own receiving and
   sending arrays plus a DMARC row Mailgun does not return. Values are never hardcoded, and no value
   is an IP address or a hostname of ours: every record belongs to the customer's provider.
3. **Create the inbox** — `POST /api/private-email/boxes` on the verified domain. This is where
   `access_mode = 'trial'` and `trial_started_at/trial_ends_at` are written.

The response's `can_create_mailbox` (verified && receiving OK && sending-proof OK) drives the button;
`provision_mailbox` refuses independently, so an API client cannot skip the readiness check.

**DMARC:** the records page adds `TXT _dmarc v=DMARC1; p=none; rua=mailto:dmarc@<their-domain>`.
Mailgun does not return it, and Gmail/Yahoo bulk-sender rules expect it on a new domain. It is
reported with `valid: null` because Mailgun does not check it — the page never claims a verdict it
did not measure.

**Cloudflare traps the page states in plain words:** every mail record DNS-only (grey cloud, the
orange proxy breaks mail), MX priority is its own field, the DKIM TXT is one long record, and one SPF
per domain (merge `include:mailgun.org`, never add a second).

Operator config that no longer applies to trials: `FREE_INBOX_DOMAIN` and
`FREE_INBOX_WEBHOOK_SIGNING_KEY` were only used by the retired shared-address claim path. Existing
rows created by it (e.g. the probe mailbox) keep working; no new one can be created.

## Link tagging & tracked links (admin)

Every link inside an email, broadcast, signature or automation message is rewritten per recipient
into a signed redirect. A click tags the contact, can start one automation, and — separately — can
mark a completion (clicked vs completed). Migration 332 made the link-type catalogue per-tenant: one
workspace renaming a type or switching it off can never affect another's.

### Tables

- **`tags`** — gained `is_system boolean NOT NULL DEFAULT false`. A system tag is one the product
  itself created (a category's default click/completion tag); it is still an ordinary tag a contact
  can carry, a rule can trigger on, and an operator can rename.
- **`tenant_link_categories`** — the TENANT's own copy of the link-type catalogue (RLS
  `tenant_isolation`, `UNIQUE (tenant_id, slug)`). Columns: `slug`, `label`, `click_tag_name`,
  `completion_tag_name`, `completion_after_clicks`, `is_enabled`, `is_system`, `sort_order`. The
  global `link_categories` table is now only the TEMPLATE every new tenant is seeded from
  (`src/tracked_links/system_tags.rs`, mirroring `src/tags/temperature.rs`'s shape) — it is never
  read or written on a tenant's behalf at request time.
- **`tracked_links`** — one row per destination per tenant (`UNIQUE (tenant_id, target_hash)`);
  carries `category`, `automation_rule_id`, `completion_tag_id`, `completion_after_clicks`,
  `bot_filter`. Its tag set lives in `tracked_link_tags` (many tags per link).
- **`link_tokens`** / the signed `/t/:token` and `/t/:token/complete` routes — the per-recipient
  redirect and its completion signal; `link_clicks` is the click ledger (`is_bot`,
  `filtered_reason`, `completed_at`, `completion_source`), tenant-scoped like every other row here.

### Triggers and actions

- **`TagAdded`** / **`TagRemoved`** — fires once per newly-applied (or removed) tag, including a
  tag a tracked link just applied on a real click or completion.
- **`LinkClicked`** — fires on a real (non-bot) click; `trigger_config` is `{}` for "any tracked
  link" or `{link_id}` for one specific link.
- **`AddTag`** / **`RemoveTag`** — `action_config {tag_id}`.
- **`StartAutomation`** / **`StopAutomation`** — `action_config {rule_id}`; entered/stopped once per
  contact through the same `automation_entries` re-entry ledger every trigger uses, so a click
  cannot spin a loop.

### Rules worth knowing as an operator

- **Bot filter.** Known bots, scanners, previewers and empty user agents never tag, score or
  trigger anything — recorded as a filtered click, nothing else. A contact clicking 3+ distinct
  links from the same message within 15 seconds is treated as a scanner burst, not a decision.
- **Clicked vs completed.** The completion tag is never applied on an ordinary click. It lands only
  on the link's own `/complete` signal, or — when the category carries a click threshold — once the
  contact has really clicked that link enough times (`completion_after_clicks`). In the SAME
  transaction the link's OWN click tag is removed from the contact (one tag lands, the other goes):
  a tag another tracked link the contact clicked also grants is kept, a link with no completion tag
  removes nothing, and a click arriving after the completion does not put the superseded tag back.
  The click row stays in `link_clicks` as history, and the removal is written on the contact as a
  `link_tag_superseded` event (`removed`, `superseded_by`, `completion_source`, the link).
- **Loop guard with opt-in re-entry.** Every automation entry (tag-triggered, link-triggered, or
  `StartAutomation`) goes through the same re-entry ledger: entered once per contact unless the
  rule itself allows re-entry.
- **Unsubscribe is never tracked.** Opt-out and preference-centre links are never rewritten into a
  signed redirect, so declining to be mailed is never itself a trackable click.
- **Tenant separation.** Every table above carries `tenant_id` under RLS; a link, click, tag or
  category in one tenant is structurally invisible to another — `ensure_for_tenant` seeds a
  tenant's own catalogue row and tag rows, it never reads or writes another tenant's.

### MCP tools (`src/mcp_door/`)

In addition to the existing `coreswift_list_tracked_links`, `coreswift_create_tracked_link` and
`coreswift_update_tracked_link` (now also reachable with `tag_names`, `topic` and the completion
fields):

- `coreswift_list_link_clicks` — `link_id` (required), optional `limit` → the people who clicked.
- `coreswift_list_link_catalog` — optional `include_disabled` → this tenant's link-type catalogue.
- `coreswift_update_link_category` — `slug` plus optional `is_enabled`, `label`, `click_tag_name`,
  `completion_tag_name`, `completion_after_clicks` → edits the TENANT's own row only.
- `coreswift_create_link_category` — `label`, optional `click_tag_name`, `slug` → a tenant's own
  custom link type (`is_system = false`).
- `coreswift_list_automation_rules`, `coreswift_create_automation_rule`,
  `coreswift_update_automation_rule` — `trigger_type` includes `TagAdded` and `LinkClicked`;
  `action_type` includes `AddTag`, `RemoveTag`, `StartAutomation`, `StopAutomation`.
