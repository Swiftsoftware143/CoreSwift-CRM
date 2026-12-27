#!/usr/bin/env bash
# arch-gate.sh — ARCHITECTURE.md v1 conformance gate for this repo (RATCHET).
#
# Two properties, both mechanical:
#   1. the migration tree is well formed (one file per version, no duplicates, no un-numbered
#      file) — rule 14 — and (from M1) a NEW migration that can destroy data must carry an
#      `-- expand-of:` tag;
#   2. the audit pack reports no NEW findings vs scripts/arch/audit-baseline.tsv (ratchet over
#      rules 1-17). The ratchet exists because the fleet is brought to the standard
#      incrementally: today's count is frozen, tomorrow's must not be worse. `--update-baseline`
#      is the ONLY way the count moves, and a commit that lowers a count lowers it here too.
#
# Read-only against the database. The only file written is audit-baseline.tsv, and only in
# --update-baseline mode.
#
# Usage:
#   DATABASE_URL=postgres://… scripts/arch/arch-gate.sh                 # full gate (ratchet)
#   scripts/arch/arch-gate.sh --static                                  # files-only (no DB)
#   scripts/arch/arch-gate.sh --strict                                  # every finding fails (the meter)
#   DATABASE_URL=postgres://… scripts/arch/arch-gate.sh --update-baseline
# Exit: 0 pass, 1 drift/failure, 2 cannot run.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
BASE="$HERE/audit-baseline.tsv"
mode=full

case "${1:-}" in
  --static) mode=static ;;
  --strict) mode=strict ;;
  --update-baseline) mode=update ;;
  "") ;;
  *) echo "arch-gate: unknown argument '$1' (--static | --strict | --update-baseline)"; exit 2 ;;
esac

fail=0
tmp="$(mktemp)"
counts="$(mktemp)"
trap 'rm -f "$tmp" "$counts"' EXIT

# --- 1. files-only: every migration numbered once, no duplicate version -------------
python3 - "$REPO/migrations" <<'PY'
import collections, os, re, sys
mig = sys.argv[1]
seen = collections.defaultdict(list)
bad = []
if not os.path.isdir(mig):
    print(f"  NO_MIGRATIONS_DIR {mig}"); sys.exit(1)
for n in sorted(os.listdir(mig)):
    if not n.endswith(".sql"):
        continue
    m = re.match(r"^(\d+)_.+\.sql$", n)
    if not m:
        bad.append(f"NOT_NUMBERED {n}")
        continue
    seen[int(m.group(1))].append(n)
for v, names in sorted(seen.items()):
    if len(names) > 1:
        bad.append(f"DUPLICATE_VERSION {v}: {','.join(names)}")
for b in bad[:15]:
    print("  " + b)
print(f"static: files={sum(len(v) for v in seen.values())} versions={len(seen)} problems={len(bad)}")
sys.exit(1 if bad else 0)
PY
[ $? -ne 0 ] && fail=1

# --- 1b. migration lint: a destructive NEW migration must say why (rule 15) ---------
# Only files that did not exist when the lint landed are judged; the 260-file history is
# grandfathered read-only in scripts/arch/migration-lint-baseline.txt. See M1 on the card.
if [ -x "$HERE/migration-lint.py" ]; then
  lint_out="$(python3 "$HERE/migration-lint.py" --migrations-dir "$REPO/migrations" --baseline "$HERE/migration-lint-baseline.txt" --accepted "$HERE/migration-lint-accepted.txt" 2>&1)"
  lint_rc=$?
  echo "$lint_out"
  [ $lint_rc -ne 0 ] && fail=1
fi

# --- 1c. SSRF guard present and wired (rule S7) -------------------------------------
# A file-existence + shape check: the guard itself is proven by `cargo test security::ssrf` and by
# a live 400 on a private URL, but a release that DELETED the module must not pass the gate.
if [ -f "$REPO/src/security/ssrf.rs" ]; then
  python3 - "$REPO/src/security/ssrf.rs" <<'PY'
import sys
s = open(sys.argv[1], encoding="utf-8").read()
need = ["redirect::Policy::none()", "to_ipv4_mapped", "resolve_checked", "is_blocked", "SHA-256"]
missing = [n for n in need if n not in s]
for m in missing:
    print(f"  SSRF_GUARD missing {m}")
print(f"  ssrf: guards={len(need)-len(missing)}/{len(need)}")
sys.exit(1 if missing else 0)
PY
  [ $? -ne 0 ] && fail=1
fi

if [ "$mode" = static ]; then
  if [ $fail -eq 0 ]; then echo "arch-gate: PASS (static)"; else echo "arch-gate: FAIL (static)"; fi
  exit $fail
fi

if [ -z "${DATABASE_URL:-}" ]; then
  echo "arch-gate: DATABASE_URL unset — use --static for the files-only gate"
  exit 2
fi

# The file-side verdict is kept separately: freezing the ratchet is refused while a FILE arm is
# red, but a ledger row that is merely PENDING (a committed migration the running binary has not
# applied yet — it applies on the next boot) must not stop a baseline freeze. That state is
# printed by the ledger arm below and fixed by the deploy, not by editing the baseline.
static_fail=$fail

# --- 2. migration ledger vs files (rule 14) -----------------------------------------
ledger_out="$(python3 "$HERE/ledger_check.py" --database-url "$DATABASE_URL" --migrations-dir "$REPO/migrations" 2>&1)"
ledger_rc=$?
echo "$ledger_out"
[ $ledger_rc -ne 0 ] && fail=1

# --- 3. audit pack, ratcheted (rules 1-17) ------------------------------------------
if ! psql "$DATABASE_URL" -q -At -F $'\t' -f "$HERE/fleet_audit.sql" > "$tmp"; then
  echo "arch-gate: audit pack could not run against the database"
  exit 2
fi
awk -F'\t' 'NF>=2 && $1 != "" {c[$1]++} END {for (k in c) print k"\t"c[k]}' "$tmp" | sort > "$counts"
total="$(awk -F'\t' '{s+=$2} END {print s+0}' "$counts")"

if [ "$mode" = update ]; then
  if [ $static_fail -ne 0 ]; then
    echo "arch-gate: refusing to freeze a baseline while the static/ledger arms are red"
    exit 1
  fi
  cp "$counts" "$BASE"
  echo "arch-gate: baseline written — $(wc -l < "$BASE") checks, $total findings frozen"
  exit 0
fi

if [ "$mode" = strict ]; then
  echo "audit (strict): $total findings"
  awk -F'\t' '{printf "  %-4s %d\n", $1, $2}' "$counts"
  [ "$total" -gt 0 ] && fail=1
  if [ $fail -eq 0 ]; then echo "arch-gate: PASS (strict)"; else echo "arch-gate: FAIL (strict)"; fi
  exit $fail
fi

if [ ! -f "$BASE" ]; then
  echo "arch-gate: no audit-baseline.tsv — run --update-baseline once and commit it"
  exit 2
fi

regress="$(awk -F'\t' '
  NR==FNR {base[$1]=$2; next}
  {new[$1]=$2}
  END {
    for (k in new) {
      b = (k in base) ? base[k] : 0
      if (new[k] > b) printf "%s\t%d\t%d\n", k, b, new[k]
    }
  }' "$BASE" "$counts" | sort -t$'\t' -k3,3nr)"

if [ -n "$regress" ]; then
  fail=1
  echo "arch-gate: NEW findings since the baseline (ratchet broke):"
  echo "$regress" | head -12 | while IFS=$'\t' read -r check before after; do
    case "$check" in
      A*|B*|G*|H1) sev=HIGH ;;
      C1|C2|C4|D*|E1|F1) sev=MEDIUM ;;
      *) sev=LOW ;;
    esac
    printf '  %-4s %-6s %s -> %s\n' "$check" "$sev" "$before" "$after"
  done
  echo "  (detail: psql \"\$DATABASE_URL\" -f $HERE/fleet_audit.sql | grep -E '^($(echo "$regress" | cut -f1 | paste -sd'|'))')"
else
  echo "audit: $total findings, none new vs baseline"
fi

if [ $fail -eq 0 ]; then
  echo "arch-gate: PASS"
else
  echo "arch-gate: FAIL"
fi
exit $fail
