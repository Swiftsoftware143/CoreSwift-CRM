# Consents API — `/api/consent/**` (CoreSwift)

The account-facing door onto the shared consent / suppression / identity service. Every
operation the service exposes to a product has ONE named CoreSwift route, calling the service's
documented `/v1/**` endpoint with this account's own credential. The console's **Consents**
screen (`/modules/consent.js`) and the 25 `coreswift_consent_*` MCP tools call the same code.

The service's own reference (shared by every product) is in the ConsentLayer repo at
`apps/ConsentLayer/docs/02-api.md`; this page is the CoreSwift door's contract.

## Credential, tenant and role

- **Credential.** A console session (`Authorization: Bearer <session>`) or an issued account key
  (`Authorization: Bearer csk_...`). The account comes from the credential — a body that names
  `tenant_id`, `account_id`, `workspace_id` or similar is refused `400 invalid_request`.
- **Which service credential is used.** Three sealed credentials per account in
  `consent_layer_credentials`: `operator_bearer_sealed` (service role `operator`, subject
  `coreswift:<account>:operator`) for viewer/operator calls, `admin_bearer_sealed` (role
  `admin`, subject `coreswift:<account>:admin`) for administrator calls, and
  `capture_bearer_sealed` (role `system_integration`, source system `coreswift`, subject
  `coreswift:<account>:capture`) which ONLY the public-form consent capture path uses — the
  consent service accepts a `form_submission` grant from a `system_integration` credential alone.
  Connect and rotate mint all three from the account's admin credential; a disconnect clears all
  three. No row → `503 consent_not_enabled`. Provisioning: `POST /api/internal/consent-credential`
  with `x-internal-key` (operator only).
- **Role map.** read-only key → `viewer`; workspace key or account member → `operator`; account
  owner/admin session or a platform administrator's key → `admin`.
- **Fail closed.** An unreachable service, an unreadable reply, or a refused account credential
  is `503 consent_unavailable`. Nothing is allowed by default.

## Routes (25)

| # | Method & route | Role | What it does |
|---|---|---|---|
| 1 | `POST /api/consent/identities/resolve` | operator | Resolve or create an identity from identifiers |
| 2 | `POST /api/consent/identities/search` | operator | Search by identifier, name prefix or business prefix (masked results) |
| 3 | `POST /api/consent/identities/merge` | admin | Merge two identities (`confirmed: true`) |
| 4 | `POST /api/consent/identities/:id/split` | admin | Split identifiers off, or undo a merge |
| 5 | `POST /api/consent/identities/:id/identifiers` | operator | Link an identifier to an identity |
| 6 | `POST /api/consent/identities/:id/identifiers/:identifier_id/unlink` | operator | Unlink an identifier |
| 7 | `GET /api/consent/identities/:id/permissions` | viewer | Permission grid + active suppressions |
| 8 | `GET /api/consent/identities/:id/events` | viewer | Identity timeline |
| 9 | `GET /api/consent/identities/:id/warm-eligibility` | operator | May CoreSwift hold this contact? |
| 10 | `POST /api/consent/identities/:id/export` | admin | Export one identity record (audited) |
| 11 | `POST /api/consent/identities/:id/legal-holds` | admin | Place a legal hold (freezes erasure) |
| 12 | `POST /api/consent/identities/:id/erasure-requests` | operator | Request erasure (does not erase) |
| 13 | `POST /api/consent/legal-holds/:id/release` | admin | Release a legal hold |
| 14 | `POST /api/consent/erasure-requests/:id/approve` | admin | Approve erasure (requester ≠ approver, enforced by the service) |
| 15 | `POST /api/consent/events/consent` | operator | Record a consent event (grant / revoke) |
| 16 | `POST /api/consent/events/suppression` | operator; lift = admin | Record an opt-out / bounce / complaint, or LIFT (`action: "unsuppressed"`) |
| 17 | `POST /api/consent/events/engagement` | operator | Record a warm-making engagement |
| 18 | `POST /api/consent/checks` | operator | Check one contact (channel + purpose) |
| 19 | `POST /api/consent/checks/batch` | operator | Check up to 500 contacts |
| 20 | `GET /api/consent/checks/:id` | viewer | Look up a previous decision |
| 21 | `GET /api/consent/match-reviews` | operator | Open match-review queue |
| 22 | `POST /api/consent/match-reviews` | operator | Request a merge review |
| 23 | `POST /api/consent/match-reviews/:id/dismiss` | operator | Dismiss a match review |
| 24 | `POST /api/consent/imports` | operator | Import permission records (`dry_run` or commit) |
| 25 | `GET /api/consent/imports/:id` | operator | Import report |

A read-only key is additionally limited at the boundary to the three `GET` reads in this table.

## This account's own capture wording and capture evidence (local routes, not proxied)

The exact sentence a person agrees to on the account's public newsletter page and public lead form
is stored in CoreSwift (`consent_wording`, one row per purpose), not in the service. These three
routes read and write it and show the evidence the forms recorded.

| # | Method & route | Role | What it does |
|---|---|---|---|
| 26 | `GET /api/consent/wording` | viewer | Both consent sentences (`newsletter`, `marketing`) with the version string each currently has |
| 27 | `PUT /api/consent/wording` | admin | Save one sentence: `{purpose, text}`. A changed word is a NEW version (`<date>.<revision>`); the same sentence changes nothing (`changed: false`) |
| 28 | `GET /api/consent/captures` | viewer | The newest 20 answers from the public forms: purpose, granted/denied, wording version, evidence reference (submission id), masked address, and delivery state (`sent`, `queued`, `refused`) with the reason |

A `read_only` key may call the two `GET` routes and is refused the `PUT` at the boundary. The
MCP door carries the same three as `coreswift_consent_wording_get`,
`coreswift_consent_wording_set` and `coreswift_consent_captures_list`.

## Examples (synthetic)

Check one contact:

```json
POST /api/consent/checks
{"subject":{"identifier":{"kind":"email","value":"riley.qa@example.invalid"}},
 "channel":"email","purpose":"marketing","correlation_key":"spring-launch/riley"}
```

```json
200 {"decision_id":"0198…","attempt":1,"allowed":false,"code":"suppressed",
     "reason":"The person opted out of all email contact.","must_block":true,
     "valid_until":"2026-12-20T09:32:00Z"}
```

Record an opt-out (writes carry an idempotency key; the same request replays with
`"replayed": true`, a different request under the same key is `409 idempotency_conflict`):

```json
POST /api/consent/events/suppression
{"subject":{"identifier":{"kind":"email","value":"riley.qa@example.invalid"}},
 "event":{"channel":"email","purpose":"marketing","action":"revoked","reason":"opt_out",
          "source":{"system":"coreswift","record_id":"coreswift-console"},
          "captured_at":"2026-12-20T09:30:00Z",
          "actor":{"kind":"operator","reference":"coreswift-console"},
          "idempotency_key":"coreswift:console-opt-out:1"}}
```

## Errors and codes

CoreSwift's door answers `{"error": true, "code": "<code>", "message": "<plain sentence>",
"retryable": <bool>}` and flattens the service's own error envelope into that shape.

| HTTP | `code` examples | Meaning |
|---|---|---|
| 400 | `invalid_request` | wrong shape, or the body named a tenant |
| 401 | `unauthorized` | no session and no valid key |
| 403 | `forbidden` | the credential's role is below the route's gate |
| 404 | `not_found` | no such record **in this account** |
| 409 | `conflict`, `idempotency_conflict` | rule conflict or a reused idempotency key |
| 422 | `rule_refused` | the consent rules refuse the change |
| 429 | `rate_limited` | slow down (`retryable: true`) |
| 503 | `consent_not_enabled`, `consent_unavailable` | fail-closed: not provisioned, or service down/refused |

Decision codes come from the service (`allowed_by_consent`, `suppressed`,
`permission_not_established`, …) and are returned unchanged in the check response.

## Idempotency, limits, webhooks, versioning

- **Idempotency.** Writes carry `idempotency_key`, unique per source system. Replay returns the
  first receipt with `replayed: true`; a different request under the same key → `409`.
- **Rate limits** (per account credential, at the service): checks 50/s burst 200; writes 20/s;
  lookups 60 then 1/s; bulk jobs 10 then 1/5s. Opt-outs are never rate limited.
- **Webhooks.** Inbound texts are received by the service at its signed webhook endpoint
  (`POST /v1/webhooks/texts/:endpoint`), verified and replay-protected there; CoreSwift does not
  re-expose it. The CoreSwift mail-gate already mirrors its own outbound opt-outs/bounces to
  `POST /v1/suppression-events`.
- **Versioning.** The consent service's routes are `/v1`; the CoreSwift door is `/api/consent`
  and additive: new operations add rows, an existing route's method/path/role never changes
  without a deprecation note here and a successor route. No route is removed without a carded
  client migration.

## Sender-side opt-out pushes (kanban t_d06431a6)

CoreSwift mirrors its own opt-outs to `POST /v1/suppression-events` with the account's own stored
**operator** credential from `consent_layer_credentials` (never logged), in the background AFTER
the local row is committed (never in the request path):

| Local row / door | Event | Key includes |
|---|---|---|
| `email_suppressions` (one-click, public page, bounce, complaint, manual) | `email` · purpose per `purpose_for_suppression` (bulk→marketing, notification→service, transactional→transactional, all→all) · `revoked` · `opt_out`/`bounce`/`complaint` | local row id + `created_at` |
| `sms_suppressions` (STOP / STOPALL keyword) | `sms` · `marketing` for `scope: sms`; one event per purpose (`marketing` + `service`) for `scope: all` · `suppressed` · `opt_out` (or service reason for bounce/complaint) · actor `person/sms_stop` | local row id + `created_at` |
| `newsletter_list_opt_outs` | `email` · `newsletter` · `revoked` · `opt_out` | local row id + `created_at` |
| `contacts.sms_opt_in = false` edit outside `sms_suppressions` (console/API) | `sms` · one event per purpose (`marketing` + `service`) · `suppressed` · `opt_out` · actor `person/contact_opt_out` | contact id + edit time |

Rules: a bounded POST (client timeout, default 1.5 s); at most 2 retries with backoff, only on
5xx or a reply carrying `retryable: true` (a 4xx is logged as a bug and never retried); no
credential for the account → skipped with a log; a failed push is logged and never fails the
person's opt-out. The idempotency key changes on a real re-opt-out: an SMS START lift followed by
a second STOP resets the row's `created_at`; an email suppression lift deletes the row (a new
insert gets a new id); a newsletter resubscribe deletes the row. The same local row replayed
returns `replayed: true`. **Lifts are never pushed from the local rows** — ConsentLayer lifts are
admin-only with evidence (the SMS START reply uses the account's admin credential).
