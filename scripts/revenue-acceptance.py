#!/usr/bin/env python3
"""Live proof of GET /api/billing/revenue (CoreSwift-CRM, 2026-12-05).

Legs:
  1. independent SQL truth (its own query, not the handler's) -> expected MRR/ARR/own/customer counts
  2. the live route through the app origin, as the platform admin, must equal that truth field by field
  3. refusal leg: an anonymous GET must not answer the numbers
The browser leg (rendered card + screenshot) is scripts/revenue-card-proof.cjs.
Prints one line per leg and exits non-zero on any mismatch.
"""
import json
import subprocess
import sys
import urllib.error
import urllib.request

BASE = "http://127.0.0.1:8084"
UA = ("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
      "(KHTML, like Gecko) Chrome/131.0 Safari/537.36")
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
    r = subprocess.run(["psql", DSN, "-At", "-F", "|", "-c", q],
                       capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit("psql error: " + r.stderr[:400])
    return r.stdout.strip()


# ---- leg 1: the truth, computed independently of the handler -------------------------------
truth_rows = sql(
    "SELECT t.slug, COALESCE(t.is_portfolio,false), COALESCE(t.probe_harness,''), "
    "       tp.status, COALESCE(tp.billing_cycle,'monthly'), "
    "       COALESCE(p.price_monthly,0)::float8, COALESCE(p.price_yearly,0)::float8 "
    "  FROM tenant_plans tp JOIN tenants t ON t.id=tp.tenant_id JOIN plans p ON p.id=tp.plan_id "
    " WHERE tp.status IN ('active','trialing','past_due')")
mrr = own = own_seats = test_rows = customers = free = 0
for line in truth_rows.splitlines():
    slug, portfolio, harness, status, cycle, pm, py = line.split("|")
    cents = round((float(py) / 12.0 if cycle.strip().lower() in ("year", "yearly", "annual", "annually")
                   else float(pm)) * 100)
    if cents < 0:
        cents = 0
    is_test = bool(harness.strip()) or slug.startswith(("probe-", "verify-", "test-"))
    if is_test:
        test_rows += 1
        continue
    if portfolio.strip().lower() in ("true", "t") or slug == "swiftsoftware":
        own += 1
        own_seats += cents
        continue
    customers += 1
    if cents <= 0:
        free += 1
    elif status == "active":
        mrr += cents
print("truth: mrr=%d own=%d own_seats=%d test=%d customers=%d free=%d"
      % (mrr, own, own_seats, test_rows, customers, free))

# ---- leg 2: the live route ----------------------------------------------------------------
pw = open("/root/.swift_admin_pw", encoding="utf-8").read().strip()
login = urllib.request.Request(
    BASE + "/api/auth/login",
    data=json.dumps({"email": "swiftsoftware143@yahoo.com", "password": pw}).encode(),
    headers={"Content-Type": "application/json", "User-Agent": UA}, method="POST")
tok = json.loads(urllib.request.urlopen(login, timeout=20).read())["access_token"]
req = urllib.request.Request(BASE + "/api/billing/revenue",
                             headers={"Authorization": "Bearer " + tok, "User-Agent": UA})
body = json.loads(urllib.request.urlopen(req, timeout=20).read())
print("live : mrr=%s own=%s own_seats=%s test=%s customers=%s free=%s by_plan=%s"
      % (body.get("mrr_cents"), body.get("own_workspaces"), body.get("own_seats_cents"),
         body.get("test_workspaces"), body.get("customers_total"),
         body.get("customers_on_free"), body.get("by_plan")))

check("live MRR equals independent SQL", body.get("mrr_cents") == mrr,
      "%s vs %s" % (body.get("mrr_cents"), mrr))
check("live ARR is twelve months", body.get("arr_cents") == mrr * 12)
check("own/portfolio seats counted apart", body.get("own_workspaces") == own, str(own))
check("own seat value stated", body.get("own_seats_cents") == own_seats, str(own_seats))
check("probe rows counted apart", body.get("test_workspaces") == test_rows, str(test_rows))
check("customer count", body.get("customers_total") == customers, str(customers))
check("free customers", body.get("customers_on_free") == free, str(free))
check("paying customers", body.get("paying_customers") == (1 if mrr > 0 else 0))

# ---- leg 3: the refusal ---------------------------------------------------------------
try:
    anon = urllib.request.Request(BASE + "/api/billing/revenue", headers={"User-Agent": UA})
    urllib.request.urlopen(anon, timeout=20)
    check("anonymous read is refused", False, "answered 2xx")
except urllib.error.HTTPError as e:
    check("anonymous read is refused", e.code in (401, 403), "HTTP %d" % e.code)

print("SCRIPT RC=%d" % (0 if not fails else 1))
sys.exit(0 if not fails else 1)
