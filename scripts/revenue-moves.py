#!/usr/bin/env python3
"""Non-vacuity leg for GET /api/billing/revenue: does the figure MOVE with the data?

A revenue card that reads $0 forever is indistinguishable from a hard-coded zero. This leg seats a
throwaway PROBE workspace on a paid plan (Starter, $29) for the length of one read, shows the route's
counters move (the probe bucket grows and MRR does NOT, which is the anti-flattery rule), then deletes
the workspace BY ID in a finally and asserts the numbers are back.

Fixture is stamped `probe_harness='revenue-proof'` so the fleet's own probe sweep can identify it if
this process is killed; it is deleted by the id this script minted, never by a predicate.
"""
import json
import subprocess
import sys
import urllib.request
import uuid

BASE = "http://127.0.0.1:8084"
UA = ("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
      "(KHTML, like Gecko) Chrome/131.0 Safari/537.36")
TAG = "revproof-" + uuid.uuid4().hex[:10]
TID = str(uuid.uuid4())
fails = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (" — " + detail if detail else ""))
    if not ok:
        fails.append(name)


env = {}
for line in open("/etc/swift/env/coreswift.env", encoding="utf-8"):
    line = line.strip()
    if line and not line.startswith("#") and "=" in line:
        k, v = line.split("=", 1)
        env[k] = v.strip().strip('"')
DSN = env["DATABASE_URL"]


def sql(q):
    r = subprocess.run(["psql", DSN, "-At", "-c", q], capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(r.stderr[:400])
    return r.stdout.strip()


pw = open("/root/.swift_admin_pw", encoding="utf-8").read().strip()
login = urllib.request.Request(
    BASE + "/api/auth/login",
    data=json.dumps({"email": "swiftsoftware143@yahoo.com", "password": pw}).encode(),
    headers={"Content-Type": "application/json", "User-Agent": UA}, method="POST")
tok = json.loads(urllib.request.urlopen(login, timeout=20).read())["access_token"]


def revenue():
    req = urllib.request.Request(BASE + "/api/billing/revenue",
                                 headers={"Authorization": "Bearer " + tok, "User-Agent": UA})
    return json.loads(urllib.request.urlopen(req, timeout=20).read())


before = revenue()
print("before: mrr=%s test=%s own=%s own_seats=%s"
      % (before["mrr_cents"], before["test_workspaces"], before["own_workspaces"],
         before["own_seats_cents"]))

try:
    sql("INSERT INTO tenants (id, name, slug, is_active, is_portfolio, probe_harness, created_at, updated_at) "
        "VALUES ('%s', 'Revenue Proof Fixture', '%s', true, false, 'revenue-proof', now(), now())" % (TID, TAG))
    sql("INSERT INTO tenant_plans (id, tenant_id, plan_id, status, billing_cycle, created_at, updated_at) "
        "SELECT gen_random_uuid(), '%s', id, 'active', 'monthly', now(), now() FROM plans WHERE slug = 'starter'" % TID)
    print("fixture: tenant %s / %s seated on starter (probe_harness=revenue-proof)" % (TAG, TID))

    during = revenue()
    print("during: mrr=%s test=%s own=%s own_seats=%s"
          % (during["mrr_cents"], during["test_workspaces"], during["own_workspaces"],
             during["own_seats_cents"]))
    check("the probe bucket grows with the live row",
          during["test_workspaces"] == before["test_workspaces"] + 1,
          "%s -> %s" % (before["test_workspaces"], during["test_workspaces"]))
    check("a PROBE workspace on a paid plan never inflates MRR",
          during["mrr_cents"] == before["mrr_cents"], str(during["mrr_cents"]))
    check("own/portfolio seats are untouched by it",
          during["own_seats_cents"] == before["own_seats_cents"])
finally:
    sql("DELETE FROM tenants WHERE id = '%s'" % TID)
    left = sql("SELECT count(*) FROM tenants WHERE id = '%s'" % TID)
    print("teardown: rows_by_id_after=%s" % left)
    check("fixture deleted by id", left == "0")

after = revenue()
print("after : mrr=%s test=%s own=%s own_seats=%s"
      % (after["mrr_cents"], after["test_workspaces"], after["own_workspaces"],
         after["own_seats_cents"]))
check("counters returned to the pre-fixture values",
      after["test_workspaces"] == before["test_workspaces"]
      and after["mrr_cents"] == before["mrr_cents"]
      and after["own_seats_cents"] == before["own_seats_cents"])
print("SCRIPT RC=%d" % (0 if not fails else 1))
sys.exit(0 if not fails else 1)
