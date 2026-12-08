#!/usr/bin/env python3
"""tags-analytics-ui-doors — the Tags and Analytics SCREENS are wired to the same /api/v1 routes the
API and MCP door expose (kanban t_21b29b36).

Registers a throwaway workspace through the public sign-up door, marks it a probe, creates one contact
over the API, then drives the live console in real Chromium (`ui-doors-proof.cjs`): create a tag from
the Tags screen, assign it to a contact from the screen, rename it from the screen, and read the
per-tag and per-automation analytics. Every write the screen issues must name the /api/v1 path the
API exposes (no browser-only path), and the effects are read back from the API itself.

    python3 scripts/tags-analytics-ui-doors.py                 # http://127.0.0.1:8084
    python3 scripts/tags-analytics-ui-doors.py --keep          # leave the probe for inspection

Cleaned up at the end (tenant cascade), with the residue count asserted.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import secrets
import subprocess
import sys
import time
import urllib.error
import urllib.request

HARNESS = "tags-analytics-ui-doors"
HERE = os.path.dirname(os.path.abspath(__file__))
CJS = os.path.join(os.path.dirname(HERE), "scripts", "ui-doors-proof.cjs")
PASS: list[str] = []
FAIL: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


class Db:
    def __init__(self, container: str, db_container: str) -> None:
        url = subprocess.run(["docker", "exec", container, "printenv", "DATABASE_URL"],
                             capture_output=True, text=True, check=True).stdout.strip()
        m = re.match(r"postgres://([^:]+):([^@]+)@[^/]+/(\w+)", url)
        if not m:
            raise SystemExit("cannot parse DATABASE_URL from the app container")
        self.user, self.password, self.name = m.groups()
        self.db_container = db_container

    def q(self, sql: str) -> list[list[str]]:
        out = subprocess.run(
            ["docker", "exec", "-e", f"PGPASSWORD={self.password}", self.db_container,
             "psql", "-U", self.user, "-d", self.name, "-At", "-F", "\x1f", "-v", "ON_ERROR_STOP=1", "-c", sql],
            capture_output=True, text=True)
        if out.returncode != 0:
            raise SystemExit(f"SQL failed: {out.stderr.strip()}\n{sql[:300]}")
        return [line.split("\x1f") for line in out.stdout.splitlines() if line.strip()]

    def one(self, sql: str) -> str:
        rows = self.q(sql)
        return rows[0][0] if rows else ""


def http(method: str, url: str, body=None, token: str | None = None) -> tuple[int, dict]:
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    req.add_header("User-Agent", "coreswift-tags-ui-doors/1")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            raw = r.read().decode()
            return r.status, (json.loads(raw) if raw else {})
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, (json.loads(raw) if raw else {})
        except json.JSONDecodeError:
            return e.code, {"raw": raw}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    ap.add_argument("--container", default="coreswiftcrm")
    ap.add_argument("--db-container", default="swift-postgres")
    ap.add_argument("--keep", action="store_true")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    db = Db(args.container, args.db_container)
    stamp = time.strftime("%H%M%S")
    email = f"probe-ui-{stamp}@example.invalid"
    password = "Pr0be-" + secrets.token_hex(6)
    tag = f"ProbeUI Alpha {stamp}"
    newtag = f"ProbeUI Beta {stamp}"
    shot = "/opt/swift/audits/t_21b29b36/ui-doors.png"
    os.makedirs(os.path.dirname(shot), exist_ok=True)

    print(f"== probe workspace {email} ==")
    st, body = http("POST", f"{base}/api/auth/register",
                    {"name": "Probe UI owner", "email": email, "password": password,
                     "account_name": f"probe-ui-{stamp}"})
    token = body.get("access_token") or (body.get("data") or {}).get("access_token")
    check("the probe workspace signs up", st in (200, 201) and bool(token), f"http {st} {json.dumps(body)[:160]}")
    if not token:
        return 1
    db.q(f"UPDATE tenants SET probe_harness = '{HARNESS}' WHERE id IN "
         f"(SELECT tenant_id FROM users WHERE email = '{email}')")

    st, body = http("POST", f"{base}/api/contacts",
                    {"first_name": "Probe", "last_name": "UITag", "email": f"probe-ui-contact-{stamp}@example.invalid"}, token)
    contact = body.get("id") or (body.get("contact") or {}).get("id")
    if not contact:
        st2, body2 = http("GET", f"{base}/api/contacts?per_page=10", None, token)
        for c in (body2.get("contacts") or []):
            if c.get("last_name") == "UITag":
                contact = c.get("id")
                break
    check("the probe contact exists", bool(contact), f"http {st} {contact}")

    # The card's fourth acceptance clause: a tag assigned OVER THE API must be visible on the contact
    # in the UI. Assign it here, with the browser not yet open, so the screen can only be reading.
    api_tag = "Source: Google"
    st, body = http("POST", f"{base}/api/v1/tags", {"name": api_tag}, token)
    check("a tag is created over the API", st in (200, 201), f"http {st}")
    st, body = http("POST", f"{base}/api/v1/contacts/{contact}/tags", {"name": api_tag}, token)
    check("the tag is assigned to the contact over the API", st in (200, 201), f"http {st} {json.dumps(body)[:120]}")

    try:
        check("the browser harness is present", os.path.exists(CJS), CJS)
        env = dict(os.environ, EMAIL=email, PW=password, CONTACT=str(contact), TAG=tag, NEWTAG=newtag,
                   SHOT=shot, APITAG=api_tag, NODE_PATH="/opt/swift/browser-run/node_modules")
        run = subprocess.run(["node", CJS], capture_output=True, text=True, timeout=420, env=env)
        line = ""
        for ln in reversed(run.stdout.strip().splitlines()):
            if ln.startswith("{"):
                line = ln
                break
        if not line:
            check("the harness returned a verdict", False, (run.stdout[-400:] + run.stderr[-400:]))
            return 1
        data = json.loads(line)
        for c in data.get("checks", []):
            check("UI: " + c["name"], c["pass"], c.get("detail", ""))
        jserr = [e for e in data.get("errors", [])]
        check("no JavaScript error on the console during the walk", not jserr, "; ".join(jserr)[:300])
        # A Free probe seat always carries one 402 from the boot dashboard's plan-gated tile
        # (/api/tickets/stats) — pre-existing and outside this card's endpoints. Everything else
        # must be clean.
        non2xx = data.get("httpErrors", [])
        card = [h for h in non2xx if "/api/tickets/" not in h]
        check("every screen call of this card answered 2xx", not card, "; ".join(card)[:300])
        if len(non2xx) != len(card):
            print(f"  note  pre-existing plan-gated tile on a Free seat: {len(non2xx) - len(card)} x /api/tickets/*")
    finally:
        if args.keep:
            print(f"\n== kept: {email} (probe_harness={HARNESS}) ==")
        else:
            print("\n== cleanup ==")
            db.q(f"DELETE FROM tenants WHERE probe_harness = '{HARNESS}'")
            db.q(f"DELETE FROM users WHERE email = '{email}'")
            left = db.one(f"SELECT count(*) FROM tenants WHERE probe_harness = '{HARNESS}'")
            orphan = db.one(f"SELECT count(*) FROM users WHERE email = '{email}'")
            check("Z1 no probe workspace left behind", left == "0", f"left={left}")
            check("Z2 no probe user left behind", orphan == "0", f"left={orphan}")

    print(f"\n== RESULT: {len(PASS)} passed, {len(FAIL)} failed ==")
    for f in FAIL:
        print("  FAILED:", f)
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
