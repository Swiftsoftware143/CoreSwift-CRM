# scripts/arch/ — the mechanical side of ARCHITECTURE.md v1

Everything here is read-only against the database and runnable by hand, by CI, and by the deploy.

| file | what it proves |
|---|---|
| `fleet_audit.sql` | the data-housing/security rules, one row per finding |
| `ledger_check.py` | `_sqlx_migrations` == `migrations/*.sql`, sha384 per file, nothing failed |
| `migration-lint.py` | a NEW migration that can destroy data carries `-- expand-of: <reason>` (rule 15) |
| `migration-lint-accepted.txt` | findings accepted for an ALREADY-APPLIED migration, pinned to its sha384 + reason; a new migration is never accepted there |
| `arch-gate.sh` | runs the above; **ratchet** — no NEW findings vs `audit-baseline.tsv`, ledger must match |
| `audit-baseline.tsv` | the frozen count per check id. The only way it moves is `--update-baseline` in a commit that explains the movement |

The strict meter lives one level up: `scripts/fleet-audit.sh` fails on ANY finding. It is the
number the architecture programme (card t_2d83618d) drives to zero; the gate is what stops it
going back up.

## Usage

```bash
scripts/arch/arch-gate.sh --static                          # files only, no DB (CI)
DATABASE_URL=… scripts/arch/arch-gate.sh                    # full ratchet gate
DATABASE_URL=… scripts/arch/arch-gate.sh --strict            # every finding fails (the meter)
DATABASE_URL=… scripts/arch/arch-gate.sh --update-baseline   # freeze today's counts (commit it)
DATABASE_URL=… scripts/fleet-audit.sh                        # the meter, with per-check counts
```

Exit codes: `0` pass, `1` drift / new finding, `2` cannot run (no DB, no baseline).

## Baseline at the start of the programme (2026-12-07)

794 findings across 14 checks — that is the migration programme's work queue, not an accepted
state. It goes down one module at a time; a commit that lowers a count lowers the baseline in the
same commit so the improvement cannot silently regress.

| check | what it is | count |
|---|---|---|
| A1 | `tenant_id` nullable | 10 |
| B1 | tenant table without row-level security | 160 |
| B4 | RLS scope with zero policies | 160 |
| C1 | timestamp without time zone | 1 |
| C2 | `status` text with no CHECK | 7 |
| C3 | lifecycle booleans | 60 |
| C4 | integer (serial) primary key | 4 |
| D1 | index that does not lead with `tenant_id` | 123 |
| D2 | foreign key with no leading-column index | 120 |
| E1 | `jsonb` outside the two legal places | 93 |
| F2 | PostgreSQL enum type | 4 |
| G1 | possible secret column | 13 |
| G2 | secret column without `key_version` | 9 |
| H2 | tenant table with no `created_at` | 30 |
