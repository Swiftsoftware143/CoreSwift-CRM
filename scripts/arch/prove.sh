#!/usr/bin/env bash
# prove.sh — the acceptance evidence for kanban t_522c1af9 (tenant separation at the database).
#
# Prints ONE block of numbers, all read from the LIVE database and the LIVE container:
#   * the role the app actually connects as, and that it can neither bypass RLS nor own a table;
#   * how many tables carry tenant_id and how many are ENABLE + FORCE row-level secured;
#   * the cross-tenant acceptance (read arm, write arm, no-scope arm, service arm) from
#     scripts/arch/cross-tenant-rls-test.sh, which connects ONLY as the app role;
#   * the app's own boot verdict and readiness.
#
# Usage: set -a; . /etc/swift/env/coreswift.env; set +a; bash scripts/arch/prove.sh
set -uo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OWNER="${MIGRATION_DATABASE_URL:-${DATABASE_URL:-}}"
[ -n "$OWNER" ] || { echo "prove: no database URL"; exit 2; }

echo "== 1. role posture (as the OWNER sees it)"
psql "$OWNER" -At -F ' | ' -c "
  SELECT rolname, rolsuper, rolbypassrls, rolcanlogin, rolcreatedb, rolcreaterole
    FROM pg_roles WHERE rolname = 'app_coreswiftcrm'"
echo -n "tables owned by app_coreswiftcrm: "
psql "$OWNER" -At -c "SELECT count(*) FROM pg_tables WHERE schemaname='public' AND tableowner='app_coreswiftcrm'"

echo "== 2. coverage"
psql "$OWNER" -At -F ' | ' -c "
  WITH t AS (
    SELECT c.relname, c.relrowsecurity AND c.relforcerowsecurity AS forced,
           EXISTS (SELECT 1 FROM pg_policies p WHERE p.schemaname='public' AND p.tablename=c.relname) AS policied
      FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
     WHERE n.nspname='public' AND c.relkind='r'
       AND EXISTS (SELECT 1 FROM information_schema.columns ic
                    WHERE ic.table_schema='public' AND ic.table_name=c.relname AND ic.column_name='tenant_id'))
  SELECT (SELECT count(*) FROM t) || ' table(s) with tenant_id',
         (SELECT count(*) FROM t WHERE forced) || ' ENABLE+FORCE',
         (SELECT count(*) FROM t WHERE policied) || ' policied'"
echo -n "tenant-scoped child tables kept true by trigger: "
psql "$OWNER" -At -c "SELECT count(*) FROM rls_tenant_child_map"

echo "== 3. cross-tenant acceptance (app role only)"
bash "$REPO/scripts/arch/cross-tenant-rls-test.sh" 2>&1 | sed 's/^/   /'

echo "== 4. live app"
echo -n "   /api/ready            "
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:8084/api/ready
docker logs --since 30m coreswiftcrm 2>&1 \
  | grep -E "tenancy posture|tenancy fail-closed|TENANCY GAP" \
  | sed 's/^/   /' | tail -4
