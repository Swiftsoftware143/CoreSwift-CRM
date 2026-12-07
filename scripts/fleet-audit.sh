#!/usr/bin/env bash
# fleet-audit.sh — the METER for ARCHITECTURE.md v1 in this app.
#
#   DATABASE_URL=postgres://... scripts/fleet-audit.sh        # or pass the URL as $1
#
# STRICT BY DESIGN: any finding is a non-zero exit. That is the point — Stage 2 of the
# architecture programme (card t_2d83618d) measured this app at 794 findings and the number
# has to go down, module by module, until §5 is green. A pack that cannot fail is not a meter.
#
# `scripts/arch/arch-gate.sh` is the ratchet used by CI/deploy: it tolerates today's frozen
# count and refuses only NEW findings. Use this script to watch progress; use the gate to
# stop regressions.
#
# Read-only: the pack is catalogue SELECTs against a TEMP table; this wrapper writes nothing.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DB_URL="${1:-${DATABASE_URL:-}}"
if [ -z "$DB_URL" ]; then
  echo "fleet-audit: DATABASE_URL is not set" >&2
  exit 2
fi
command -v psql >/dev/null 2>&1 || { echo "fleet-audit: psql not installed" >&2; exit 2; }

tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT

if ! psql "$DB_URL" -q -At -F $'\t' -f "$ROOT/scripts/arch/fleet_audit.sql" > "$tmp"; then
  echo "fleet-audit: the audit pack could not run" >&2
  exit 2
fi

total=$(wc -l < "$tmp")
echo "fleet-audit: $total findings"
awk -F'\t' '{c[$1]++; if (c[$1]==1) sev[$1]=$2} END {for (k in c) printf "  %-4s %-6s %d\n", k, sev[k], c[k]}' "$tmp" | sort
echo "fleet-audit: ledger —"
python3 "$ROOT/scripts/arch/ledger_check.py" --database-url "$DB_URL" --migrations-dir "$ROOT/migrations" || total=$((total + 1))

if [ "$total" -gt 0 ]; then
  echo "fleet-audit: FAIL ($total findings — see above)"
  exit 1
fi
echo "fleet-audit: PASS"
exit 0
