#!/usr/bin/env python3
"""Acceptance: an operator's "view as customer" session can boot the console.

The console's boot asks GET /api/auth/me who the session is and treats a 401 as a DEAD token
(`reconcileSession`/`resumeFromServer` -> `logout(true)`). An impersonation token's subject is the
OPERATOR while the request runs inside the IMPERSONATED workspace's row-level-security scope, so the
subject's `users` row is invisible there — measured live 2026-12-09, `/api/auth/me` answered 401 to a
valid impersonation token and "Switch business" / "Open portfolio company" dropped the operator at
the sign-in screen (crm_token deleted).

This script re-proves the fix from the outside, against a running app, and fails loudly:

  1. the operator's own session is unchanged (200, own workspace name);
  2. an impersonation session answers 200 and names the IMPERSONATED workspace;
  3. /api/auth/invites answers inside an impersonation session (it parsed its bearer by hand);
  4. the impersonation session is NOT elevated: an operator-only route still refuses it (403);
  5. tenancy holds: contacts read inside the impersonated workspace belong to that workspace.

Usage:
  python3 scripts/impersonation-me-acceptance.py                 # live app, default tenant
  python3 scripts/impersonation-me-acceptance.py --base http://127.0.0.1:8084
Env: SWIFT_ADMIN_PW overrides /root/.swift_admin_pw.
Exit 0 = every leg passed; 1 = at least one leg failed (the failed leg is named).
"""
import argparse
import json
import os
import sys
import urllib.error
import urllib.request

UA = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
OPERATOR_EMAIL = "swiftsoftware143@yahoo.com"
# A real, non-portfolio workspace. Override with --tenant.
DEFAULT_TENANT = "be64f81e-0545-4119-b45e-8242b6a05967"

failures = []


def check(name, ok, detail):
    print(("PASS " if ok else "FAIL ") + name + " — " + detail)
    if not ok:
        failures.append(name)


def req(base, method, path, tok=None, body=None):
    data = json.dumps(body).encode() if body is not None else None
    headers = {"User-Agent": UA, "Content-Type": "application/json"}
    if tok:
        headers["Authorization"] = "Bearer " + tok
    r = urllib.request.Request(base + path, data=data, method=method, headers=headers)
    try:
        resp = urllib.request.urlopen(r, timeout=20)
        return resp.status, resp.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="https://app.coreswiftcrm.com")
    ap.add_argument("--tenant", default=DEFAULT_TENANT)
    args = ap.parse_args()
    base = args.base.rstrip("/")

    pw = os.environ.get("SWIFT_ADMIN_PW") or open("/root/.swift_admin_pw").read().strip()
    status, body = req(base, "POST", "/api/auth/login", body={"email": OPERATOR_EMAIL, "password": pw})
    if status != 200 or b"access_token" not in body:
        print("FAIL sign-in — status %s %s" % (status, body[:160]))
        return 1
    admin = json.loads(body)["access_token"]

    # 1. the operator's own session is unchanged
    status, body = req(base, "GET", "/api/auth/me", admin)
    d = json.loads(body) if status == 200 else {}
    own_name = d.get("account_name")
    check("operator session", status == 200 and own_name == "SwiftSoftware",
          "status=%s account_name=%r" % (status, own_name))

    # mint the "view as customer" token the console's two buttons mint
    status, body = req(base, "POST", "/api/admin/impersonate", admin, {"tenant_id": args.tenant})
    if status != 200 or b"impersonation_token" not in body:
        print("FAIL impersonate mint — status %s %s" % (status, body[:160]))
        return 1
    imp = json.loads(body)["impersonation_token"]

    # 2. the impersonation session boots: 200, and names the workspace it is acting FOR
    status, body = req(base, "GET", "/api/auth/me", imp)
    d = json.loads(body) if status == 200 else {}
    member = d.get("team_member") or {}
    check("view-as /auth/me", status == 200,
          "status=%s (the console logs out on 401)" % status)
    check("view-as names the customer's workspace",
          str(member.get("account_id") or "") == args.tenant and bool(d.get("account_name")),
          "account_id=%r account_name=%r" % (member.get("account_id"), d.get("account_name")))

    # 3. the hand-parsed-bearer route answers inside an impersonation session
    status, body = req(base, "GET", "/api/auth/invites", imp)
    check("view-as /auth/invites", status == 200, "status=%s %s" % (status, body[:100].decode("utf-8", "replace")))

    # 4. NOT elevated: an operator-only surface still refuses the impersonation token
    status, _ = req(base, "GET", "/api/admin/tenants", imp)
    check("view-as is not elevated", status == 403, "status=%s (expected 403)" % status)

    # 5. tenancy: rows read inside the view-as session belong to the impersonated workspace
    status, body = req(base, "GET", "/api/contacts", imp)
    tenants = set()
    if status == 200:
        for row in json.loads(body).get("contacts", []):
            tenants.add(str(row.get("tenant_id") or row.get("account_id") or ""))
    check("view-as reads only the impersonated workspace", status == 200 and tenants <= {args.tenant},
          "status=%s tenant_ids=%s" % (status, sorted(tenants)))

    print("\n%d leg(s) failed" % len(failures) if failures else "\nALL LEGS PASSED")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
