#!/usr/bin/env bash
# gate-selftest.sh — rule 15 (scripts/arch/migration-lint.py) proven in BOTH directions.
#
# WHY (kanban t_1c0c7c24): the lint matched destructive keywords in raw text, so a `DELETE FROM`
# inside a `CREATE OR REPLACE FUNCTION … $tag$ … $tag$` body — a BEFORE DELETE trigger that runs
# when a row is deleted, not when the migration runs — was called a migration-level destroy. The
# demanded remedy (`-- expand-of:` on the file) is ILLEGAL once the migration is applied: sqlx
# compares each file's sha384 with the `_sqlx_migrations` ledger row and refuses to boot on
# mismatch, so tagging the file crash-loops the live app. The fix elides stored-routine
# DEFINITIONS only; `DO $$ … $$` still executes at migration time and is still judged.
#
# Each case below writes ONE synthetic migration into a throwaway dir and runs the SAME lint the
# pre-push gate (arm 3f) runs. It must FIRE where a statement really executes at migration level
# and stay QUIET where a statement only lives inside a stored routine or a comment. Then the real
# tree is gated with the real gate.
#
# Usage: bash scripts/arch/gate-selftest.sh
# Exit: 0 every direction as expected, 1 a direction regressed, 2 cannot run.
set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
LINT="$HERE/migration-lint.py"

[ -f "$LINT" ] || { echo "gate-selftest: no migration-lint.py next to this script"; exit 2; }

W="$(mktemp -d)"
trap 'rm -rf "$W"' EXIT
: > "$W/baseline.txt"            # empty baseline: the one synthetic file is always judged as NEW

pass=0
bad=0

# run_case <label> <expect: fail|pass> <sql>
run_case() {
  local label="$1" expect="$2" sql="$3"
  local d="$W/case"
  rm -rf "$d"; mkdir -p "$d/migrations"
  printf '%s\n' "$sql" > "$d/migrations/900_case.sql"
  local out rc verdict
  out="$(python3 "$LINT" --migrations-dir "$d/migrations" --baseline "$W/baseline.txt" --accepted "$W/no-accepted.txt" 2>&1)"
  rc=$?
  case $rc in 0) verdict=pass ;; 1) verdict=fail ;; *) verdict=error ;; esac
  if [ "$verdict" = "$expect" ]; then
    printf '  ok    %-56s expected=%-4s got=%s\n' "$label" "$expect" "$verdict"
    pass=$((pass + 1))
  else
    printf '  FAIL  %-56s expected=%-4s got=%s\n' "$label" "$expect" "$verdict"
    printf '%s\n' "$out" | sed 's/^/          /'
    bad=$((bad + 1))
  fi
}

echo "== rule 15: statements that EXECUTE at migration level must still be tagged"
run_case "migration-level DELETE FROM, no tag" fail \
'DELETE FROM public.contacts WHERE id = 1;'

run_case "migration-level TRUNCATE, no tag" fail \
'TRUNCATE public.contacts;'

run_case "migration-level DROP COLUMN, no tag" fail \
'ALTER TABLE public.contacts DROP COLUMN legacy_ref;'

run_case "migration-level SET NOT NULL, no tag" fail \
'ALTER TABLE public.contacts ALTER COLUMN email SET NOT NULL;'

run_case "DELETE inside a multi-line DO block, no tag" fail \
'DO $do$
BEGIN
    DELETE FROM public.tag_assignments WHERE entity_id = 1;
END;
$do$;'

run_case "DROP TABLE inside a DO block, no tag" fail \
'DO $$
BEGIN
    DROP TABLE public.retired_widgets;
END;
$$;'

# plpgsql is often written inline; the first statement in the block shares a line with `DO $$ BEGIN`
# and a line-anchored regex alone would miss it (measured while fixing this rule).
run_case "inline DO \$\$ BEGIN DELETE …, no tag" fail \
'DO $$ BEGIN DELETE FROM public.tag_assignments WHERE entity_id = 1; END $$;'

run_case "DELETE after THEN inside a DO block, no tag" fail \
'DO $$
BEGIN
    IF to_regclass('"'"'public.tag_assignments'"'"') IS NOT NULL THEN DELETE FROM public.tag_assignments WHERE entity_id = 1; END IF;
END;
$$;'

run_case "tagged DROP TABLE at migration level" pass \
'-- expand-of: retired_widgets is empty and no reader survives 812
DROP TABLE public.retired_widgets;'

run_case "tagged inline DO \$\$ BEGIN DELETE …" pass \
'-- expand-of: the backfill removes rows the 812 job already re-created
DO $$ BEGIN DELETE FROM public.tag_assignments WHERE entity_id = 1; END $$;'

run_case "DO block that only MENTIONS a delete in a notice, no tag" pass \
'DO $$
BEGIN
    RAISE NOTICE '"'"'no delete from public.contacts here'"'"';
END;
$$;'

echo "== rule 15: a stored routine BODY is DDL, not execution (the 291 shape)"
run_case "DELETE only inside CREATE FUNCTION body, no tag" pass \
"CREATE OR REPLACE FUNCTION public.contacts_delete_polymorphic_children()
 RETURNS trigger
 LANGUAGE plpgsql
AS \$function\$
BEGIN
    DELETE FROM tag_assignments
     WHERE entity_type = 'contact' AND entity_id = OLD.id;
    DELETE FROM list_members
     WHERE contact_id = OLD.id;
    RETURN OLD;
END;
\$function\$;"

run_case "DELETE only inside CREATE FUNCTION body, \$\$ tag, no tag" pass \
'CREATE OR REPLACE FUNCTION public.f() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM tag_assignments WHERE entity_id = OLD.id;
    RETURN OLD;
END;
$$;'

run_case "DROP TABLE only inside a PROCEDURE body, no tag" pass \
'CREATE OR REPLACE PROCEDURE public.purge_old() LANGUAGE plpgsql AS $body$
BEGIN
    DROP TABLE public.staging_rows;
END;
$body$;'

run_case "two routines, different tags, no tag" pass \
'CREATE OR REPLACE FUNCTION public.a() RETURNS trigger LANGUAGE plpgsql AS $a$
BEGIN
    DELETE FROM tag_assignments WHERE entity_id = OLD.id;
    RETURN OLD;
END;
$a$;
CREATE OR REPLACE FUNCTION public.b() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM list_members WHERE contact_id = OLD.id;
    RETURN OLD;
END;
$$;'

# The elision must be BOUNDED: text after the definition is a migration-level statement and is
# judged. If the regex over-reached, this case would pass and quietly hide a real destroy.
run_case "routine body THEN migration-level DELETE, no tag" fail \
"CREATE OR REPLACE FUNCTION public.f() RETURNS trigger LANGUAGE plpgsql AS \$function\$
BEGIN
    DELETE FROM tag_assignments WHERE entity_id = OLD.id;
    RETURN OLD;
END;
\$function\$;

DELETE FROM public.contacts WHERE id = 1;"

run_case "routine body THEN a tagged migration-level DELETE" pass \
"CREATE OR REPLACE FUNCTION public.f() RETURNS trigger LANGUAGE plpgsql AS \$function\$
BEGIN
    DELETE FROM tag_assignments WHERE entity_id = OLD.id;
    RETURN OLD;
END;
\$function\$;

-- expand-of: the 812 backfill re-creates every row this removes
DELETE FROM public.contacts WHERE id = 1;"

# A body that mentions the old shape in a comment is still body text, not a statement.
run_case "comment mentioning DROP TABLE, no statement" pass \
'-- was: DROP TABLE public.old_thing  (kept for the readers of 812)
SELECT 1;'

echo "== rule 15: an APPLIED migration is accepted only by the sha384 of its exact bytes"
# run_acc <label> <expect> <sql> <accepted-line template or "-"> [case filename]
# `__SHA__` in the template becomes the sha384 of the synthetic file written for this case.
run_acc() {
  local label="$1" expect="$2" sql="$3" tpl="$4" fname="${5:-900_case.sql}"
  local d="$W/case_acc"
  rm -rf "$d"; mkdir -p "$d/migrations"
  printf '%s\n' "$sql" > "$d/migrations/$fname"
  local sha; sha="$(sha384sum "$d/migrations/$fname" | cut -d' ' -f1)"
  if [ "$tpl" = "-" ]; then : > "$W/accepted.txt"; else printf '%s\n' "${tpl//__SHA__/$sha}" > "$W/accepted.txt"; fi
  local out rc verdict
  out="$(python3 "$LINT" --migrations-dir "$d/migrations" --baseline "$W/baseline.txt" --accepted "$W/accepted.txt" 2>&1)"
  rc=$?
  case $rc in 0) verdict=pass ;; 1) verdict=fail ;; *) verdict=error ;; esac
  if [ "$verdict" = "$expect" ]; then
    printf '  ok    %-56s expected=%-5s got=%s\n' "$label" "$expect" "$verdict"
    pass=$((pass + 1))
  else
    printf '  FAIL  %-56s expected=%-5s got=%s\n' "$label" "$expect" "$verdict"
    printf '%s\n' "$out" | sed 's/^/          /'
    bad=$((bad + 1))
  fi
}

run_acc "applied DELETE accepted by exact sha384 + reason" pass \
'DELETE FROM public.contacts WHERE id = 1;' \
'# applied before the rule could tag it
__SHA__  900_case.sql  applied 2026-12-26; retired rows have no reader'

run_acc "accepted record with a stale sha384 still fails" fail \
'DELETE FROM public.contacts WHERE id = 1;' \
'000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000  900_case.sql  stale hash'

run_acc "accepted record for a different filename still fails" fail \
'DELETE FROM public.contacts WHERE id = 1;' \
'__SHA__  901_other.sql  wrong file'

run_acc "accepted record with no reason is an error (fail closed)" error \
'DELETE FROM public.contacts WHERE id = 1;' \
'__SHA__  900_case.sql'

echo "== the real tree: the gate the push actually runs (arm 3f)"
if [ -d "$REPO/migrations" ]; then
  out="$(bash "$REPO/scripts/arch/arch-gate.sh" --static 2>&1)"
  rc=$?
  printf '%s\n' "$out" | sed 's/^/  /'
  if [ $rc -eq 0 ]; then
    printf '  ok    %-56s expected=pass got=pass\n' "arch-gate.sh --static (real migrations/)"
    pass=$((pass + 1))
  else
    printf '  FAIL  %-56s expected=pass got=fail(rc=%s)\n' "arch-gate.sh --static (real migrations/)" "$rc"
    bad=$((bad + 1))
  fi
else
  echo "  skip  arch-gate.sh --static (no migrations/ beside this copy — chassis)"
fi

echo "gate-selftest: cases_ok=$pass cases_bad=$bad"
[ $bad -eq 0 ] && echo "gate-selftest: PASS" || echo "gate-selftest: FAIL"
[ $bad -eq 0 ]
