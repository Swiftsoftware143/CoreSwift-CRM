#!/usr/bin/env python3
"""Live proof of CoreSwift-CRM's in-app sign-in attempt guard (kanban t_7be42aa6).

Arms:
  A control: one wrong password, fresh address + fresh IP  -> 401 invalid credentials (not 429)
  B ladder : 5 wrong passwords for one probe address from one IP -> 401 x5, then 6th -> 429
             with Retry-After + the fleet sentence
  C account-keyed: same probe address, DIFFERENT IP          -> 429 (the ACCOUNT is locked, not just the IP)
  D db     : rows for the account and IP key exist, locked_until in the future, scope='login' only
Cleanup is in finally: the guard rows are deleted by their exact keys (scope, key_kind, key_hash);
no tenants/users are created, so there is nothing else to sweep.
"""
import hashlib
import json
import os
import random
import subprocess
import sys
import time
import urllib.error
import urllib.request

BASE = "http://127.0.0.1:8084"
TAG = "probe-attguard-%d" % int(time.time())
EMAIL = TAG + "@example.invalid"
WRONG = "not-the-password-%d" % random.randint(1000, 9999)
UA = ("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) "
      "Chrome/131.0.0.0 Safari/537.36")


def sha(s):
    return hashlib.sha256(s.encode()).hexdigest()


def env_url():
    for p in ("/etc/swift/env/coreswiftcrm.env", "/etc/swift/env/coreswift.env"):
        if os.path.exists(p):
            for line in open(p):
                if line.startswith("DATABASE_URL="):
                    return line.split("=", 1)[1].strip().strip('"').strip("'")
    raise SystemExit("no DATABASE_URL")


DB = env_url()


def psql(q):
    r = subprocess.run(["psql", DB, "-At", "-c", q], capture_output=True, text=True)
    if "ERROR:" in r.stderr:
        raise SystemExit("psql error: " + r.stderr.strip().splitlines()[0] + " q=" + q)
    return [ln for ln in r.stdout.splitlines() if ln.strip()]


def login(ip, email=EMAIL, password=WRONG):
    body = json.dumps({"email": email, "password": password}).encode()
    req = urllib.request.Request(BASE + "/api/auth/login", data=body, method="POST",
                                 headers={"Content-Type": "application/json",
                                          "User-Agent": UA, "X-Real-IP": ip})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, dict(r.headers), r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read().decode()


IP_B = "198.51.100.%d" % random.randint(20, 90)
IP_C = "198.51.100.%d" % random.randint(100, 160)
IP_A = "198.51.100.%d" % random.randint(170, 220)
IP_D = "198.51.100.%d" % random.randint(221, 250)
keys = [("account", sha(EMAIL)), ("ip", sha(IP_B))]
results = {}
fails = []


def check(name, ok, detail):
    results[name] = ("PASS" if ok else "FAIL", detail)
    if not ok:
        fails.append(name + ": " + detail)


try:
    # Control: an unlocked address is still refused as a plain bad credential.
    st, hd, body = login(IP_A, email=TAG + "-control@example.invalid")
    check("A control 401", st == 401 and "Too many attempts" not in body, "status=%s body=%s" % (st, body[:160]))

    # Ladder: 5 failures then a lock.
    ladder = []
    for i in range(5):
        st, hd, body = login(IP_B)
        ladder.append(st)
        time.sleep(0.3)
    check("B1 five failures are 401", ladder == [401] * 5, "statuses=%s" % ladder)

    st, hd, body = login(IP_B)
    msg = body
    check("B2 sixth is 429 with Retry-After", st == 429 and hd.get("Retry-After", "").isdigit(),
          "status=%s retry_after=%s body=%s" % (st, hd.get("Retry-After"), msg[:200]))
    check("B3 fleet sentence", "Too many attempts. Try again in 15 minutes, or reset your password." in msg,
          "body=%s" % msg[:200])
    ra = int(hd.get("Retry-After", "0") or 0)
    check("B4 retry_after ~15min", 850 <= ra <= 900, "retry_after=%s" % ra)

    # Account-keyed: same address from a fresh IP is still refused.
    st, hd, body = login(IP_C)
    check("C account-keyed 429", st == 429 and "Too many attempts" in body,
          "status=%s body=%s" % (st, body[:160]))

    # DB shape.
    rows = psql("select scope,key_kind,attempts,offence_count,"
                "(locked_until > now())::text from auth_attempt_guards where key_hash in ('%s','%s')"
                % (keys[0][1], keys[1][1]))
    got = sorted("|".join(r.split("|")[:2]) for r in rows)
    check("D1 both keys locked in db", got == ["account|login", "ip|login"], "rows=%s" % rows)
    check("D2 offence counted", all(r.split("|")[3] == "1" for r in rows) and all(r.split("|")[4] == "true" for r in rows),
          "rows=%s" % rows)
    scopes = psql("select distinct scope from auth_attempt_guards where key_hash in ('%s','%s')"
                  % (keys[0][1], keys[1][1]))
    check("D3 login bucket only (reset untouched)", scopes == ["login"], "scopes=%s" % scopes)
finally:
    psql("delete from auth_attempt_guards where key_hash in ('%s','%s')" % (keys[0][1], keys[1][1]))
    left = psql("select count(*) from auth_attempt_guards where key_hash in ('%s','%s')"
                % (keys[0][1], keys[1][1]))
    check("E cleanup residue 0", left == ["0"], "count=%s" % left)

# After cleanup the same address is usable again (the lock was the row, not a stuck state).
st, hd, body = login(IP_D)
check("F post-cleanup 401 again", st == 401 and "Too many attempts" not in body, "status=%s" % st)
psql("delete from auth_attempt_guards where key_hash = '%s'" % sha(IP_D))

for k in sorted(results):
    print("%-32s %s  %s" % (k, results[k][0], results[k][1]))
print("FAILS=%d" % len(fails))
print("SCRIPT RC=%d" % (1 if fails else 0))
sys.exit(1 if fails else 0)
