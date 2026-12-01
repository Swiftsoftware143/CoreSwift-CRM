#!/usr/bin/env python3
"""test-rows-acceptance — proves POST /api/v1/admin/test-rows on the RUNNING build.

Arms (each asserted against live HTTP + a direct database count):

  A  dry run returns a COUNT and the actual ROWS, and writes nothing.
  B  the deletable set is only the reserved-identity class (RFC 2606/6761 domains and
     probe-shaped local parts); a row the SQL prefilter catches but the classifier refuses
     (a real customer whose NAME says "probe") is reported, never offered; a commit carrying
     an id the dry run did not list is refused whole.
  C  the deletion writes exactly one audit_logs row per workspace, naming who/when/ids.
  D  a human address on a fleet mail domain (david@swiftsoftware.net) is NOT machinery:
     listed as report-only, never deletable, and still present afterwards.

A probe workspace (no users, so no person signs in) carries the rows, each stamped with its
own source tag; everything the probe created is removed at the end and the zero is printed.

    python3 scripts/test-rows-acceptance.py [--base http://127.0.0.1:8084]
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid

ENV_FILE = "/etc/swift/env/coreswift.env"
PASS: list[str] = []
FAIL: list[str] = []
PROTECTED = {"dana.whitfield@gmail.com", "dispatch@xridedrivers.com", "nobody-sink@xridedrivers.com"}

RESERVED = re.compile(r"@([a-z0-9-]+\.)*(invalid|test|local|localhost)$|@([a-z0-9-]+\.)*example\.(com|net|org)$", re.I)
MACHINE_LOCAL = re.compile(r"^(probe[-+._]|probe\+|canary[-+._]|verify|bounce\+|zzprobe|zz[-_.]|zz$|smoke[-+._]|e2e[-+._]|captureaudit|bcprobe|ceo-rule-probe)", re.I)


def env(name: str) -> str:
    for line in open(ENV_FILE):
        line = line.strip()
        if line.startswith(name + "="):
            return line.split("=", 1)[1].strip().strip('"').strip("'")
    raise SystemExit(f"{name} not in {ENV_FILE}")


DB = env("DATABASE_URL")
SECRET = env("JWT_SECRET")


def sql(q: str) -> str:
    r = subprocess.run(["psql", DB, "-tAF|", "-c", q], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit("psql failed: " + r.stderr.strip()[:400])
    return r.stdout.strip()


def one(q: str) -> str:
    out = sql(q)
    return out.splitlines()[0] if out else ""


def b64(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).decode().rstrip("=")


def mint(user_id: str, tenant_id: str, role: str) -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": user_id, "aid": tenant_id, "role": role,
                           "exp": now + 900, "iat": now, "aud": None, "iss": None},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(SECRET.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def post(base: str, path: str, token: str, payload: dict) -> tuple[int, dict]:
    data = json.dumps(payload).encode()
    req = urllib.request.Request(base + path, data=data, method="POST",
                                 headers={"Authorization": "Bearer " + token,
                                          "Content-Type": "application/json",
                                          "Accept": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            raw = r.read().decode()
            return r.status, (json.loads(raw) if raw.strip().startswith("{") else {"raw": raw})
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, {"raw": raw[:400]}


def check(name: str, ok: bool, detail: str) -> None:
    (PASS if ok else FAIL).append(name)
    print(("  PASS " if ok else "  FAIL ") + f"{name}: {detail}")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    a = ap.parse_args()
    base = a.base.rstrip("/")

    health = {}
    try:
        with urllib.request.urlopen(base + "/api/health", timeout=15) as r:
            health = json.loads(r.read().decode())
    except Exception as e:  # noqa: BLE001
        print(f"health unreadable: {e}")
    print(f"build under test: commit {health.get('commit')} built_at {health.get('built_at')}")

    admin = one("SELECT id||'|'||tenant_id||'|'||role||'|'||email FROM users "
                "WHERE is_platform_admin AND is_active LIMIT 1")
    if not admin:
        raise SystemExit("no platform admin to act as")
    a_id, a_tid, a_role, a_email = admin.split("|")
    tok = mint(a_id, a_tid, a_role)
    print(f"acting as platform admin {a_email} | base {base}")

    tag = uuid.uuid4().hex[:8]
    src = f"trprobe-{tag}"
    tid = str(uuid.uuid4())
    rows = {
        "A": ("Test Row Probe A", f"probe-{tag}@example.invalid"),
        "B": ("Test Row Probe B", f"probe-{tag}@swiftsoftware.dev"),
        "B2": ("Zz Fixture Row", f"zzprobe-{tag}@zaarhub.com"),
        "D": ("david", "david@swiftsoftware.net"),
        "F": ("Probe", "jordan.ellis@northstar-logistics.com"),
        "E": ("Marcus Hale", "marcus.hale@harborline.com"),
        "G": ("1-Tom-Plumber Melbourne", None),
    }
    ids: dict[str, str] = {}
    audit_before = 0
    try:
        sql(f"INSERT INTO tenants (id, name, slug, is_active) VALUES "
            f"('{tid}','testrows probe {tag}','tr-probe-{tag}',true)")
        for key, (name, email) in rows.items():
            cid = str(uuid.uuid4())
            ids[key] = cid
            first, _, last = name.partition(" ")
            email_sql = "NULL" if email is None else f"'{email}'"
            sql("INSERT INTO contacts (id, tenant_id, first_name, last_name, email, source) VALUES "
                f"('{cid}','{tid}','{first}','{last}',{email_sql},'{src}')")
        audit_before = int(one(f"SELECT COUNT(*) FROM audit_logs WHERE tenant_id='{tid}'"))

        # ── A: the seeded rows exist and are selected ─────────────────────────────────────
        seeded = one(f"SELECT COUNT(*) FROM contacts WHERE source='{src}'")
        check("A1 seeds present", seeded == "7", f"contacts stamped '{src}' = {seeded} (expected 7)")

        r, body = post(base, "/api/v1/admin/test-rows", tok, {"dry_run": True})
        deletable = set(body.get("deletable_ids") or [])
        listed = {row["id"]: row for ws in body.get("workspaces", []) for row in ws.get("rows", [])}
        totals = body.get("totals") or {}
        check("A2 dry run answers",
              r == 200 and body.get("deleted") == 0 and isinstance(body.get("deletable_ids"), list),
              f"HTTP {r} | deleted={body.get('deleted')} | tier A={totals.get('tier_a')} "
              f"B={totals.get('tier_b')} C={totals.get('tier_c')} protected={totals.get('protected')} "
              f"| deletable_ids={len(deletable)}")
        check("A3 rows, not just a count",
              ids["A"] in listed and ids["B"] in listed and listed[ids["A"]].get("email") == rows["A"][1],
              f"listed row for seed A: tier={listed.get(ids['A'], {}).get('tier')} "
              f"why={listed.get(ids['A'], {}).get('why')}")
        check("A4 dry run writes nothing",
              int(one(f"SELECT COUNT(*) FROM audit_logs WHERE tenant_id='{tid}'")) == audit_before,
              f"audit_logs in probe workspace before={audit_before} after dry run="
              f"{one(f'SELECT COUNT(*) FROM audit_logs WHERE tenant_id={chr(39)}{tid}{chr(39)}')}")

        # ── B: only the reserved-identity class is offered ─────────────────────────────────
        offered = [ids["A"], ids["B"], ids["B2"]]
        check("B1 probe rows selected",
              all(i in deletable for i in offered),
              f"offered: A={ids['A'] in deletable} B={ids['B'] in deletable} B2={ids['B2'] in deletable}")
        check("B2 real customer not offered",
              ids["E"] not in deletable and ids["E"] not in listed,
              f"plain customer row in listing={ids['E'] in listed} deletable={ids['E'] in deletable}")
        check("B3 prefilter-caught customer refused",
              ids["F"] in listed and listed[ids["F"]].get("tier") == "C"
              and not listed[ids["F"]].get("deletable") and ids["F"] not in deletable,
              f"name says probe, address is a customer: tier={listed.get(ids['F'], {}).get('tier')} "
              f"deletable={listed.get(ids['F'], {}).get('deletable')} why={listed.get(ids['F'], {}).get('why')}")
        check("B4 no-address listing not a test row",
              ids["G"] not in listed and ids["G"] not in deletable,
              f"directory listing with no mailbox in census={ids['G'] in listed}")
        check("B5 no protected address offered",
              not (deletable & set(i for i in [ids["D"]])),
              f"human-on-fleet-domain deletable={ids['D'] in deletable}")

        # Independent re-check of the WHOLE listing: nothing human-shaped is ever offered.
        offenders = []
        for cid in deletable:
            em = one(f"SELECT COALESCE(email,'')||'|'||COALESCE(t.probe_harness,'') "
                     f"FROM contacts c JOIN tenants t ON t.id=c.tenant_id WHERE c.id='{cid}'")
            email, _, harness = em.partition("|")
            local = email.rsplit("@", 1)[0] if "@" in email else email
            if email.lower() in PROTECTED:
                offenders.append(f"{email} (protected)")
            elif not (RESERVED.search(email) or MACHINE_LOCAL.match(local) or harness.strip()):
                offenders.append(email)
        check("B6 listing is only reserved/machine identities", not offenders,
              f"deletable ids examined={len(deletable)} offenders={offenders[:5] or 'none'}")

        # A commit carrying an id the dry run never listed is refused, whole, and deletes nothing.
        listing = body.get("listing", "")
        r2, b2 = post(base, "/api/v1/admin/test-rows", tok,
                      {"dry_run": False, "ids": [ids["A"], ids["D"]], "confirm": "DELETE TEST ROWS",
                       "listing": listing})
        left = one(f"SELECT COUNT(*) FROM contacts WHERE id='{ids['A']}'")
        check("B7 unlisted id refused whole",
              r2 == 400 and "listing" in json.dumps(b2).lower() and left == "1",
              f"HTTP {r2} | seed A still present={left} | {json.dumps(b2)[:120]}")
        r2b, b2b = post(base, "/api/v1/admin/test-rows", tok,
                        {"dry_run": False, "ids": offered, "confirm": "delete test rows", "listing": listing})
        check("B8 wrong typed word refused", r2b == 400,
              f"HTTP {r2b} | {json.dumps(b2b)[:100]}")

        # ── C: delete the three that prove themselves, with an audit row ───────────────────
        r3, b3 = post(base, "/api/v1/admin/test-rows", tok,
                      {"dry_run": False, "ids": offered, "confirm": "DELETE TEST ROWS", "listing": listing})
        gone = one(f"SELECT COUNT(*) FROM contacts WHERE id IN ('{ids['A']}','{ids['B']}','{ids['B2']}')")
        check("C1 deletion lands", r3 == 200 and b3.get("deleted") == 3 and gone == "0",
              f"HTTP {r3} | deleted={b3.get('deleted')} | rows left={gone}")
        audit_row = one(
            "SELECT COUNT(*)||'|'||COALESCE(MAX(user_id::text),'-')||'|'||"
            "COALESCE(MAX(changes->>'count'),'-')||'|'||COALESCE(MAX(changes->>'run_id'),'-')||'|'||"
            "COALESCE(MAX(created_at::text),'-') FROM audit_logs WHERE "
            f"tenant_id='{tid}' AND action='test_rows.deleted'")
        n, actor, cnt, run_id, when = audit_row.split("|")
        all_ids = one("SELECT changes->'ids' FROM audit_logs WHERE "
                      f"tenant_id='{tid}' AND action='test_rows.deleted' LIMIT 1")
        listed_ids_ok = all(i in (all_ids or "") for i in offered)
        check("C2 one audit row naming who/when/ids",
              n == "1" and actor == a_id and cnt == "3" and listed_ids_ok and when != "-",
              f"rows={n} actor=platform admin? {actor == a_id} count={cnt} "
              f"all 3 ids recorded={listed_ids_ok} at={when[:19]} run={run_id[:8]}")

        # ── D: a human on a fleet mail domain is not machinery ─────────────────────────────
        d_row = listed.get(ids["D"], {})
        check("D1 human on fleet domain is report-only",
              d_row.get("tier") == "C" and d_row.get("deletable") is False
              and "report only" in (d_row.get("why") or ""),
              f"tier={d_row.get('tier')} deletable={d_row.get('deletable')} why={d_row.get('why')}")
        r4, b4 = post(base, "/api/v1/admin/test-rows", tok,
                      {"dry_run": False, "ids": [ids["D"]], "confirm": "DELETE TEST ROWS",
                       "listing": listing})
        d_left = one(f"SELECT COUNT(*) FROM contacts WHERE id='{ids['D']}'")
        check("D2 it cannot be deleted through this door",
              r4 == 400 and d_left == "1",
              f"HTTP {r4} | david@swiftsoftware.net row still present={d_left}")

        survivors = one(f"SELECT COUNT(*) FROM contacts WHERE source='{src}'")
        check("D3 non-test rows survive", survivors == "4",
              f"contacts left in probe workspace = {survivors} (D, F, E, G expected)")
    finally:
        sql(f"DELETE FROM contacts WHERE source='{src}'")
        sql(f"DELETE FROM contacts WHERE tenant_id='{tid}'")
        sql(f"DELETE FROM audit_logs WHERE tenant_id='{tid}'")
        sql(f"DELETE FROM tenants WHERE id='{tid}'")

    left = one(f"SELECT COUNT(*) FROM contacts WHERE source='{src}'")
    left_t = one(f"SELECT COUNT(*) FROM tenants WHERE slug='tr-probe-{tag}'")
    check("T1 probe torn down", left == "0" and left_t == "0",
          f"contacts with source '{src}' = {left} | probe workspaces left = {left_t}")

    print(f"\n{len(PASS)} passed, {len(FAIL)} failed | build commit {health.get('commit')} "
          f"built_at {health.get('built_at')}")
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
