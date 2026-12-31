# Milestone playbooks — coreswift-playbooks v1 (David, 31 Dec 2026)

The second library format, beside the v5 catalogue (80 playbooks). The definition lives in
`src/playbook_library/coreswift-milestone-playbooks.json`, embedded with `include_str!` so it ships in
the binary. `src/playbook_library/milestone.rs` validates it on every test run and seeds it on boot.

## What is in the format

| Piece | Where it lives | Notes |
|---|---|---|
| 13 playbooks | `library_playbooks` (`format = 'coreswift-playbooks'`) | `settings`, `starts`, `stops`, `report`, `check_first`, `types` |
| 7 automation types | `library_automation_types` + 7 new `automation_presets` rows | group (ongoing/sales/service), cap flag, `sending = false` → a rule made from one starts INACTIVE |
| 43 fields | `library_fields` | every `[Field]` used in the 13 playbooks is one of these 43 (validated) |
| 10 rules | `library_rules` | surfaced on the catalogue (`GET .../playbook-library/catalog` → `rules`) |
| Messages | `library_playbooks.messages` jsonb | `channel` (Email/Text/Task/Draft/Action), `to` (contact/owner/manager/system), `delay_minutes` (negative = before the date), `condition`, `id` |

`{business}`, `{service}`, `{link}`, `{sender}` come from the account's saved answers. `[Square
brackets]` are filled per contact/deal/ticket at send time; a blank one HOLDS that message (only
`[Thank-you gift]`, `[Comeback offer]` and `[Referral reward details]` may be blank — their line is
removed).

## Installed message channels → CoreSwift records

| Channel | Install creates | Status |
|---|---|---|
| Email / Text (to contact) | `email_campaign_steps` on one campaign: `delay_minutes` (raw), `condition_key`, `audience`, `step_key`; `delay_days` kept as the rounded gap | campaign is `draft` |
| Task (owner / manager) | an open `tasks` row (title, body, manager note) | visible work for the team |
| Draft | a `message_templates` row | template only |
| Action (system) | an `automation_rules` row (`action_type = 'PlaybookAction'`, `is_active = false`) carrying the instruction + condition | inactive draft |

## Sending is OFF until the account turns it on (rules 1 & 2)

* New table `library_sending` (per account): `sending_on` default **false**, `daily_enroll_cap`
  default **25** (editable 1–5000).
* `POST /api/v1/playbook-library/playbooks/:code/install` → always drafts.
* `POST .../playbooks/:code/turn-on` (after the Check-first confirmation) → tasks are live; the
  campaign stays `draft` while `sending_on = false`.
* `GET/PUT /api/v1/playbook-library/sending` (`{"on":true,"daily_enroll_cap":25}`) → flips the
  customer-facing campaigns and Action rules of every installed+activated v1 playbook; turning it off
  puts them straight back to `draft`.
* Nothing in this path sends mail, text or push itself: the campaign runner is the only sender and it
  only processes `status = 'active'` campaigns.

## Conditions (14 keys) — what holds on the send path

`src/playbook_library/conditions.rs`. The campaign runner asks `conditions::holds` before a step with
a `condition_key` leaves; a condition it cannot PROVE true from rows is HELD (the enrolment waits,
never sends).

| Condition | Status today |
|---|---|
| `not_rated` | proven — latest closed ticket has no `csat_score` |
| `rating_low` | proven — latest rated ticket scored 1 or 2 |
| `setup_not_finished`, `not_ordered`, `no_decision`, `not_recovered`, `still_stalled`, `not_contacted`, `not_kept_open`, `not_clicked`, `joined`, `preferences_changed`, `quiet_180`, `quiet_180_no_answer` | HELD — the app does not record the event yet (no setup/order/quote-state/click/quiet source). They stay held until that source exists. |

## Rules 3–10

| Rule | Where it is enforced today |
|---|---|
| 3 — turning on never reaches back | install creates draft campaigns with no enrolments; enrolments only start on a trigger after activation |
| 4 — time-based triggers ≤ 25 contacts/day per account, editable | `library_sending.daily_enroll_cap` (default 25) — the enrollment engine that will read it does not exist yet (time-based triggers enroll nothing today) |
| 5 — caps 2/day, 5/week (+1 marketing text/day, 3/week), sending hours, unsubscribes, suppression | existing `message_cap` and `mail_compliance` on the runner's send path |
| 6 — blank [field] holds the message | channel/field vocabulary validated at install; per-contact fill happens at send time (the runner can only send through the caps/guard) |
| 7 — texts only to marketing-text opt-ins | existing SMS compliance path |
| 8 — marketing emails carry unsubscribe + address | existing `mail_compliance` footer |
| 9 — one of each pair | `check_first` on each playbook requires the Check-first confirmation before turn-on (same gate as v5) |
| 10 — import-on-hold contacts never enrolled | the importer's hold is on the contact record; nothing enrolls held contacts today |

## API surface added

* `GET  /api/v1/playbook-library/catalog` — now also returns `automation_types` (7), `fields` (43),
  `rules` (10) and `sending` state; every playbook carries `format`, `starts`, `settings`.
* `GET  /api/v1/playbook-library/playbooks/:code` — messages expose `channel`, `to`, `condition`,
  `delay_minutes`, `id`.
* `GET/PUT /api/v1/playbook-library/sending` — the per-account sending switch + daily enrolment cap.
* 7 master presets added to `automation_presets` (`reorder-reminder`, `usage-drop-checkin`,
  `stalled-deal-alert`, `hot-lead-routing`, `ticket-rating`, `customer-milestone`,
  `message-preferences`), each `sending_default = false`.

## Migration

`migrations/384_milestone_playbooks.sql` — additive only: 3 columns on `library_playbooks`, 3
shared vocabulary tables (`library_automation_types`, `library_fields`, `library_rules`), the
tenant-scoped `library_sending` (RLS forced), 4 columns on `email_campaign_steps`
(`condition_key`, `delay_minutes`, `audience`, `step_key`) and
`automation_presets.sending_default`.
