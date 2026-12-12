#!/usr/bin/env python3
"""Fleet rule 4.14 on CoreSwift: NO MACHINE CREDENTIAL TOUCHES MONEY (kanban t_12f534d3).

David, 2026-12-11. An API key is a long-lived string; where a customer pays and the credential a
payment provider reports a sale with are not its business. This harness proves, against a REAL key
and a probe account the script creates and tears down:

  1. the money tools are GONE from this app's MCP door
     (`coreswift_booking_set_product_checkout`, `coreswift_booking_set_calendar_checkout`,
     `coreswift_booking_rotate_payment_key`, `coreswift_list_billing`);
  2. every key arm that reaches a money route answers 403 with the fleet's one sentence — on the
     MCP door (`coreswift_api`) AND on the agent door's own convenience routes
     (`/api/agent/calendars/:id/payment-checkout`, `/api/agent/resources/:id/payment-checkout`,
     `/api/agent/calendars/:id/payment-key/rotate`);
  3. nothing moved: the calendar's payment key and checkout are byte-identical afterwards;
  4. the carve-outs stay open: the plan catalogue (`billing/plans`) and a non-finance key arm;
  5. the one configuration writer a key may still carry (an address redirect) still works;
  6. residue 0 — the probe account is deleted by id.

Usage:
    python3 scripts/proof-money-door-4-14.py
    python3 scripts/proof-money-door-4-14.py --base http://127.0.0.1:8084

Exit code 0 only when every leg passed and the residue count is zero.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid

SENTENCE = ("This route moves money, so it cannot be called with an API key. "
            "Sign in to the console and use the screen instead.")
GONE_TOOLS = [
    "coreswift_list_billing",
    "coreswift_booking_set_product_checkout",
    "coreswift_booking_set_calendar_checkout",
    "coreswift_booking_rotate_payment_key",
]

PASS: list[str] = []
FAIL: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


class Db:
    """psql inside the postgres container. `app.service = 'on'` is the RLS service scope the
    probe writes through; the probe never needs a host-side credential."""

    def __init__(self, container: str, db_container: str) -> None:
        url = subprocess.run(["docker", "exec", container, "printenv", "DATABASE_URL"],
                             capture_output=True, text=True, check=True).stdout.strip()
        m = re.match(r"postgres://([^:]+):([^@]+)@[^/]+/(\w+)", url)
        if not m:
            raise SystemExit("cannot parse DATABASE_URL from the app container")
        self.user, self.password, self.name, self.db_container = (*m.groups(), db_container)

    def q(self, sql: str) -> list[list[str]]:
        out = subprocess.run(
            ["docker", "exec", "-e", f"PGPASSWORD={self.password}", self.db_container,
             "psql", "-U", self.user, "-d", self.name, "-At", "-F", "\x1f", "-v",
             "ON_ERROR_STOP=1", "-c", "SET app.service = 'on'; " + sql],
            capture_output=True, text=True)
        if out.returncode != 0:
            raise SystemExit(f"SQL failed: {out.stderr.strip()}\n{sql[:200]}")
        tags = re.compile(r"^(SET|BEGIN|COMMIT|INSERT \d|DELETE \d|UPDATE \d)$")
        return [line.split("\x1f") for line in out.stdout.splitlines()
                if line.strip() and not tags.match(line.strip())]

    def one(self, sql: str) -> str:
        rows = self.q(sql)
        return rows[0][0] if rows else ""


def http(method: str, url: str, body=None, token: str | None = None) -> tuple[int, dict]:
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, json.loads(r.read().decode() or "{}")
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw)
        except ValueError:
            return e.code, {"raw": raw[:200]}


def rpc(base: str, token: str, method: str, params: dict | None = None) -> dict:
    payload = {"jsonrpc": "2.0", "id": 1, "method": method}
    if params is not None:
        payload["params"] = params
    st, body = http("POST", f"{base}/api/mcp", payload, token)
    return body if st == 200 else {"error": {"code": st, "message": json.dumps(body)[:200]}}


def all_tool_names(base: str, token: str) -> list[str]:
    """`tools/list` is PAGINATED (the first page carries nextCursor) — page it or the census lies."""
    names: list[str] = []
    cursor = None
    while True:
        out = rpc(base, token, "tools/list", {"cursor": cursor} if cursor else None)
        result = out.get("result") or {}
        names += [t.get("name", "") for t in result.get("tools") or []]
        cursor = result.get("nextCursor")
        if not cursor:
            return names


def tool_call(base: str, token: str, name: str, args: dict) -> tuple[bool, str, dict]:
    out = rpc(base, token, "tools/call", {"name": name, "arguments": args})
    result = out.get("result") or {}
    text = ""
    for block in result.get("content") or []:
        if block.get("type") == "text":
            text = block.get("text", "")
            break
    try:
        payload = json.loads(text) if text else {}
    except ValueError:
        payload = {"text": text}
    return bool(result.get("isError")), text, payload


def mint_key(db: Db, tenant: str, user: str, role: str, name: str) -> str:
    token = "csk_" + uuid.uuid4().hex + uuid.uuid4().hex
    digest = hashlib.sha256(token.encode()).hexdigest()
    key_id = db.one(
        "INSERT INTO personal_api_keys (tenant_id, user_id, name, key_hash, key_prefix, is_active, "
        f"api_role) VALUES ('{tenant}', '{user}', '{name}', '{digest}', '{token[:12]}', true, "
        f"'{role}') RETURNING id")
    if not key_id:
        raise SystemExit("could not mint the probe key")
    return token


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    ap.add_argument("--container", default="coreswiftcrm")
    ap.add_argument("--db-container", default="swift-postgres")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    db = Db(args.container, args.db_container)
    stamp = str(int(time.time()))[-7:]
    tenant = ""
    checkout = f"https://pay.example.com/probe-414-{stamp}"

    print(f"== CoreSwift money door (rule 4.14) @ {base} · {stamp}")
    st, _ = http("GET", f"{base}/api/ready")
    if st != 200:
        print(f"FAIL  app is not ready: /api/ready answered {st}")
        return 1

    try:
        tenant = db.one(
            "INSERT INTO tenants (name, slug, is_active, probe_harness) "
            f"VALUES ('probe-414-{stamp}', 'probe-414-{stamp}', true, 'proof-money-door-4-14') "
            "RETURNING id")
        user = db.one(
            "INSERT INTO users (tenant_id, email, password_hash, name, role) "
            f"VALUES ('{tenant}', 'probe-414-{stamp}@example.invalid', 'x', 'probe owner', "
            "'account_owner') RETURNING id")
        key = mint_key(db, tenant, user, "workspace", "probe rule 4.14")
        # ADMIN KEYS INCLUDED (the rule is about the credential class, not a role): a platform admin
        # gets no more of the money door than a workspace key.
        admin_user = db.one(
            "INSERT INTO users (tenant_id, email, password_hash, name, role, is_platform_admin) "
            f"VALUES ('{tenant}', 'probe-414-admin-{stamp}@example.invalid', 'x', 'probe admin', "
            "'account_owner', true) RETURNING id")
        admin_key = mint_key(db, tenant, admin_user, "workspace", "probe rule 4.14 admin")

        # ── fixtures through the key door itself (non-finance) ────────────────────────────────
        err, text, payload = tool_call(base, key, "coreswift_api", {
            "method": "POST", "path": "booking/calendars",
            "body": {"name": f"Probe 414 {stamp}", "slug": f"probe-414-{stamp}",
                     "kind": "appointment"}})
        cal = ((payload.get("body") or {}) if not err else {}).get("id", "")
        check("fixture: a key creates a booking calendar", not err and bool(cal), text[:80])
        err, text, payload = tool_call(base, key, "coreswift_api", {
            "method": "POST", "path": f"booking/calendars/{cal}/resources",
            "body": {"name": "Probe product", "price_cents": 2500, "duration_min": 30,
                     "capacity": 1}})
        res = ((payload.get("body") or {}) if not err else {}).get("id", "")
        check("fixture: a key creates a product", not err and bool(res), text[:80])

        # The address the redirect writer needs: the redirect handler refuses a host this account
        # does not own, so a probe calendar's own subdomain is the fixture (created here, deleted by id).
        db.q(
            "INSERT INTO calendar_subdomains (calendar_id, subdomain, tenant_id) "
            f"VALUES ('{cal}', 'probe-414-{stamp}', '{tenant}')")

        # Give the calendar a provider key and a checkout FIRST, so "nothing moved" is a claim about
        # real values rather than two empty strings.
        db.q("UPDATE booking_calendars SET payment_webhook_key = 'probe-key-before', "
             f"payment_embed = 'https://pay.example.com/before' WHERE id = '{cal}'")
        before = db.one(
            f"SELECT coalesce(payment_webhook_key, '')||'|'||coalesce(payment_embed, '') "
            f"FROM booking_calendars WHERE id = '{cal}'")
        check("fixture: the calendar carries a payment key and a checkout",
              before == "probe-key-before|https://pay.example.com/before", before)

        # ── 1. the money tools are not offered ────────────────────────────────────────────────
        names = all_tool_names(base, key)
        check("the door lists tools at all", len(names) > 20, f"{len(names)} tools")
        for gone in GONE_TOOLS:
            check(f"tools/list no longer offers {gone}", gone not in names)
        check("the carve-out writer is still offered", "coreswift_domain_set_redirect" in names)

        # ── 2. the MCP door refuses every money route with the sentence ───────────────────────
        for label, method, path, body in [
            ("GET billing/summary", "GET", "billing/summary", None),
            ("GET billing/subscription", "GET", "billing/subscription", None),
            ("POST booking/calendars/:id/payment-wiring/rotate", "POST",
             f"booking/calendars/{cal}/payment-wiring/rotate", {}),
        ]:
            err, text, _ = tool_call(base, key, "coreswift_api",
                                     {"method": method, "path": path, "body": body})
            check(f"coreswift_api {label} is refused with the sentence",
                  err and SENTENCE in text, text[:120])

        # ── 3. the agent door's own payment convenience routes ───────────────────────────────
        for label, method, path, body in [
            ("calendars/:id/payment-checkout", "PATCH", f"calendars/{cal}/payment-checkout",
             {"checkout": checkout}),
            ("resources/:id/payment-checkout", "PATCH", f"resources/{res}/payment-checkout",
             {"checkout": checkout}),
            ("calendars/:id/payment-key/rotate", "POST", f"calendars/{cal}/payment-key/rotate", None),
        ]:
            st, body_json = http(method, f"{base}/api/agent/{path}", body, key)
            check(f"agent door {label} refuses the key with 403 + the sentence",
                  st == 403 and SENTENCE in json.dumps(body_json),
                  f"status={st} {json.dumps(body_json)[:120]}")

        # ── 3b. an ADMIN key is refused too ──────────────────────────────────────────────────
        st, body_json = http("PATCH", f"{base}/api/agent/calendars/{cal}/payment-checkout",
                             {"checkout": checkout}, admin_key)
        check("an ADMIN key is refused on the agent payment arm (403 + the sentence)",
              st == 403 and SENTENCE in json.dumps(body_json),
              f"status={st} {json.dumps(body_json)[:120]}")
        err, text, _ = tool_call(base, admin_key, "coreswift_api",
                                 {"method": "GET", "path": "billing/summary"})
        check("an ADMIN key is refused billing/summary through MCP",
              err and SENTENCE in text, text[:120])

        # ── 4. nothing moved ─────────────────────────────────────────────────────────────────
        after = db.one(
            f"SELECT coalesce(payment_webhook_key, '')||'|'||coalesce(payment_embed, '') "
            f"FROM booking_calendars WHERE id = '{cal}'")
        check("the calendar's payment key and checkout are unchanged",
              after == "probe-key-before|https://pay.example.com/before", after[:40])

        # ── 5. the carve-outs stay open ──────────────────────────────────────────────────────
        err, text, _ = tool_call(base, key, "coreswift_api",
                                 {"method": "GET", "path": "billing/plans"})
        check("the plan catalogue stays open to a key (no money moves)", not err, text[:100])
        err, text, _ = tool_call(base, key, "coreswift_api",
                                 {"method": "GET", "path": "contacts"})
        check("a non-finance key arm still answers (contacts)", not err, text[:100])
        err, text, _ = tool_call(base, key, "coreswift_domain_set_redirect", {
            "host": f"probe-414-{stamp}.coreswiftcrm.com", "target_url": "/pricing"})
        check("the one configuration writer a key may carry still works", not err, text[:100])

    finally:
        if tenant:
            db.q("DELETE FROM domain_redirects WHERE lower(host) = "
                 f"'probe-414-{stamp}.coreswiftcrm.com'")
            db.q("DELETE FROM calendar_subdomains WHERE lower(subdomain) = "
                 f"'probe-414-{stamp}'")
            db.q(f"DELETE FROM tenants WHERE id = '{tenant}'")
            left_t = db.one(f"SELECT count(*) FROM tenants WHERE slug LIKE 'probe-414-{stamp}%'")
            left_k = db.one(f"SELECT count(*) FROM personal_api_keys WHERE tenant_id = '{tenant}'")
            left_c = db.one("SELECT count(*) FROM booking_calendars WHERE slug = "
                            f"'probe-414-{stamp}'")
            left_r = db.one("SELECT count(*) FROM domain_redirects WHERE lower(host) = "
                            f"'probe-414-{stamp}.coreswiftcrm.com'")
            check("residue 0 (account, key, calendar, redirect all gone)",
                  (left_t, left_k, left_c, left_r) == ("0", "0", "0", "0"),
                  f"tenants={left_t} keys={left_k} calendars={left_c} redirects={left_r}")

    print(f"\n{len(PASS)} passed, {len(FAIL)} failed")
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
