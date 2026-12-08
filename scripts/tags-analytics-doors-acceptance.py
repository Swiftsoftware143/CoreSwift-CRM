#!/usr/bin/env python3
"""tags-analytics-doors-acceptance — the tag vocabulary and its analytics, over the API AND the MCP
door, workspace-scoped by the key (kanban t_21b29b36).

David (2026-12-08): "they definitely got to be wired to the API and MCP so I can have the CEOs do it
for the other accounts. As well as the front end UI."

What this proves, on a RUNNING deployment, over real HTTP, against throwaway workspaces:

  A. A CEO KEY BUILDS THE VOCABULARY OVER MCP ALONE — `coreswift_create_tag` for the four standard
     families (Source:, Interest:, Visited:, Lifecycle:), and a SECOND identical call answers the
     SAME ids (idempotent, so a re-run script cannot duplicate).
  B. THE UI'S ROUTES ARE THE API'S: POST /api/v1/tags is the same handler the Tags screen calls;
     rename (PATCH), assign (POST /api/v1/contacts/:id/tags by NAME), remove
     (DELETE /api/v1/contacts/:id/tags/:tag_id) — each idempotent, each visible on the next read.
  C. ANALYTICS MOVES: /api/v1/analytics/tags counts the assignment; /analytics/automations and
     /analytics/attribution answer with real shapes (a rule's executions, a sequence's enrolment
     states, revenue per sequence).
  D. A TAG A RULE STILL NAMES IS NOT DELETABLE: DELETE answers 409 and the body NAMES the rule; a
     tag nothing references deletes 200.
  E. SCOPING, BOTH DIRECTIONS: workspace B's key never sees or touches workspace A's tag (a read
     shows none of them, a write answers 404/409 — never an empty list pretending success), and A
     cannot touch B either. Assignment to a FOREIGN contact id is refused.
  F. ROLE GATE UNCHANGED: a read_only key reads the analytics and is refused every write.

Fixtures: two PROBE workspaces (`probe_harness = 'tags-analytics-doors-acceptance'`) with an owner
and a workspace key each, one contact each, deleted at the end cascade-and-all; the run asserts zero
residue.

    python3 scripts/tags-analytics-doors-acceptance.py                # 127.0.0.1:8084
    python3 scripts/tags-analytics-doors-acceptance.py --base https://coreswiftcrm.com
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

PASS: list[str] = []
FAIL: list[str] = []
HARNESS = "tags-analytics-doors-acceptance"
VOCAB = [
    "Source: Google",
    "Source: Referral",
    "Interest: Roofing",
    "Interest: Solar",
    "Visited: Pricing",
    "Visited: Demo",
    "Lifecycle: Lead",
    "Lifecycle: Customer",
]


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


class Db:
    """psql through the postgres container — the probe never needs a host-side credential."""

    def __init__(self, container: str, db_container: str) -> None:
        url = subprocess.run(
            ["docker", "exec", container, "printenv", "DATABASE_URL"],
            capture_output=True, text=True, check=True,
        ).stdout.strip()
        m = re.match(r"postgres://([^:]+):([^@]+)@[^/]+/(\w+)", url)
        if not m:
            raise SystemExit("cannot parse DATABASE_URL from the app container")
        self.user, self.password, self.name = m.groups()
        self.db_container = db_container

    def q(self, sql: str) -> list[list[str]]:
        out = subprocess.run(
            ["docker", "exec", "-e", f"PGPASSWORD={self.password}", self.db_container,
             "psql", "-U", self.user, "-d", self.name, "-At", "-F", "\x1f", "-v",
             "ON_ERROR_STOP=1", "-c", sql],
            capture_output=True, text=True,
        )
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
    req.add_header("User-Agent", "coreswift-tags-analytics-doors/1")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            raw = r.read().decode()
            try:
                return r.status, json.loads(raw) if raw else {}
            except json.JSONDecodeError:
                return r.status, {"raw": raw}
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw) if raw else {}
        except json.JSONDecodeError:
            return e.code, {"raw": raw}


def rpc(base: str, token: str, tool: str, args: dict, ident: int = 1) -> tuple[int, dict]:
    return http("POST", f"{base}/api/mcp",
                {"jsonrpc": "2.0", "id": ident, "method": "tools/call",
                 "params": {"name": tool, "arguments": args}}, token)


def tool_payload(body: dict) -> tuple[bool, dict]:
    """(is_error, payload) from one tools/call answer."""
    if "error" in body:
        return True, body["error"]
    result = body.get("result") or {}
    payload = result.get("structuredContent")
    if not isinstance(payload, dict):
        payload = {}
        for block in result.get("content") or []:
            if block.get("type") == "text":
                try:
                    payload = json.loads(block.get("text", "") or "{}")
                except json.JSONDecodeError:
                    payload = {"text": block.get("text", "")}
                break
    return bool(result.get("isError")), payload


def mint_key(db: Db, tenant: str, user: str, role: str, name: str) -> str:
    token = "csk_" + uuid.uuid4().hex + uuid.uuid4().hex
    digest = hashlib.sha256(token.encode()).hexdigest()
    db.q(
        "INSERT INTO personal_api_keys (tenant_id, user_id, name, key_hash, key_prefix, is_active, api_role) "
        f"VALUES ('{tenant}', '{user}', '{name}', '{digest}', '{token[:12]}', true, '{role}')"
    )
    return token


def fixture(db: Db, stamp: str, tag: str) -> dict:
    tenant = db.one(
        "INSERT INTO tenants (name, slug, is_active, probe_harness) "
        f"VALUES ('probe-{tag}-{stamp}', 'probe-{tag}-{stamp}', true, '{HARNESS}') RETURNING id"
    )
    user = db.one(
        "INSERT INTO users (tenant_id, email, password_hash, name) "
        f"VALUES ('{tenant}', 'probe-{tag}-{stamp}@example.test', 'x', 'probe-{tag} owner') RETURNING id"
    )
    contact = db.one(
        "INSERT INTO contacts (tenant_id, first_name, last_name, email) "
        f"VALUES ('{tenant}', 'Probe{tag}', 'Contact', 'probe-{tag}-{stamp}@example.invalid') RETURNING id"
    )
    return {
        "tenant": tenant,
        "user": user,
        "contact": contact,
        "key": mint_key(db, tenant, user, "workspace", f"probe-{tag}-workspace"),
        "ro_key": mint_key(db, tenant, user, "read_only", f"probe-{tag}-read-only"),
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    ap.add_argument("--container", default="coreswiftcrm")
    ap.add_argument("--db-container", default="swift-postgres")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    db = Db(args.container, args.db_container)
    stamp = time.strftime("%H%M%S")

    print(f"== probe workspaces (harness={HARNESS}, stamp={stamp}) ==")
    a = fixture(db, stamp, "ta")
    b = fixture(db, stamp, "tb")
    ids: dict[str, str] = {}

    try:
        # ── A. the CEO builds the vocabulary over MCP only ─────────────────────────────────────
        print("\n-- A. vocabulary over MCP (a CEO key, no browser) --")
        for i, name in enumerate(VOCAB):
            st, body = rpc(base, a["key"], "coreswift_create_tag", {"name": name}, ident=100 + i)
            err, payload = tool_payload(body)
            row = payload.get("body") if isinstance(payload, dict) else None
            check(f"A1 MCP create_tag {name!r}", bool(st == 200 and not err and isinstance(row, dict) and row.get("id")),
                  f"http {st} {json.dumps(payload)[:120]}")
            if isinstance(row, dict) and row.get("id"):
                ids[name] = row["id"]
        # second identical run must answer the SAME ids (idempotent)
        again_ok = True
        for i, name in enumerate(VOCAB):
            st, body = rpc(base, a["key"], "coreswift_create_tag", {"name": name}, ident=200 + i)
            err, payload = tool_payload(body)
            row = payload.get("body") if isinstance(payload, dict) else None
            if err or not isinstance(row, dict) or row.get("id") != ids.get(name):
                again_ok = False
                print(f"      mismatch for {name}: {json.dumps(payload)[:160]}")
        check("A2 a SECOND create_tag run returns the SAME ids (idempotent)", again_ok)
        listed: dict[str, str] = {}
        st, body = rpc(base, a["key"], "coreswift_list_tags", {"limit": 200}, ident=300)
        err, payload = tool_payload(body)
        for item in ((payload.get("body") or {}).get("items") or payload.get("items") or []):
            listed[item.get("name", "")] = item.get("id", "")
        check("A3 list_tags shows the eight standard tags in this workspace",
              all(n in listed for n in VOCAB), f"{len(listed)} names")

        # ── B. the API: rename, assign by name, remove, and idempotency ────────────────────────
        print("\n-- B. API: same routes the UI calls --")
        roof = ids["Interest: Roofing"]
        st, body = http("PATCH", f"{base}/api/v1/tags/{roof}", {"name": "Interest: Roofing & Gutters"}, a["key"])
        check("B1 PATCH /api/v1/tags/:id renames", st == 200 and body.get("name") == "Interest: Roofing & Gutters",
              f"http {st} {json.dumps(body)[:120]}")
        ids["Interest: Roofing & Gutters"] = roof

        st, body = http("POST", f"{base}/api/v1/contacts/{a['contact']}/tags",
                        {"name": "Interest: Roofing & Gutters"}, a["key"])
        first_assign = body.get("id")
        check("B2 POST /api/v1/contacts/:id/tags by NAME assigns", bool(st in (200, 201) and first_assign),
              f"http {st} {json.dumps(body)[:140]}")
        st, body2 = http("POST", f"{base}/api/v1/contacts/{a['contact']}/tags",
                         {"name": "Interest: Roofing & Gutters"}, a["key"])
        check("B3 the same assign twice is ONE assignment", st in (200, 201) and body2.get("id") == first_assign,
              f"http {st} {json.dumps(body2)[:120]}")

        st, body = http("GET", f"{base}/api/v1/tags/entity/contact/{a['contact']}", None, a["key"])
        mine = body.get("assignments") or []
        check("B4 the contact shows the tag in the UI's own read",
              st == 200 and any(x.get("tag_id") == roof for x in mine), f"{len(mine)} assignments")

        st, body = http("GET", f"{base}/api/v1/analytics/tags", None, a["key"])
        rows = body.get("tags") or []
        count = next((int(r[3]) for r in rows if r[0] == roof), None)
        check("B5 analytics/tags counts the assignment", st == 200 and count == 1, f"count={count}")

        st, body = http("DELETE", f"{base}/api/v1/contacts/{a['contact']}/tags/{roof}", None, a["key"])
        check("B6 DELETE /api/v1/contacts/:id/tags/:tag_id removes", st == 200 and body.get("removed") is True,
              f"http {st} {json.dumps(body)[:120]}")
        st, body = http("DELETE", f"{base}/api/v1/contacts/{a['contact']}/tags/{roof}", None, a["key"])
        check("B7 removing again answers removed=false (idempotent)", st == 200 and body.get("removed") is False,
              f"http {st} {json.dumps(body)[:120]}")

        # ── C. analytics shapes ─────────────────────────────────────────────────────────────────
        print("\n-- C. analytics --")
        st, body = http("GET", f"{base}/api/v1/analytics/automations", None, a["key"])
        check("C1 analytics/automations answers rules + sequences",
              st == 200 and isinstance(body.get("rules"), list) and isinstance(body.get("sequences"), list),
              f"http {st}")
        if body.get("sequences"):
            s = body["sequences"][0]
            need = ["enrolled", "completed", "goal_exits", "conversion_pct", "opt_out_rate", "channels"]
            check("C2 a sequence carries the card's numbers", all(k in s for k in need), ",".join(need))
        st, body = http("GET", f"{base}/api/v1/analytics/attribution", None, a["key"])
        check("C3 analytics/attribution answers sequences[]",
              st == 200 and isinstance(body.get("sequences"), list), f"http {st}")
        # a rule + a won deal, so both views carry a real row
        rule_tag = ids["Visited: Pricing"]
        db.q(
            "INSERT INTO automation_rules (tenant_id, name, trigger_type, trigger_config, action_type, action_config) "
            f"VALUES ('{a['tenant']}', 'probe remembers a pricing visit', 'TagAdded', "
            f"'{{\"tag_id\": \"{rule_tag}\"}}'::jsonb, 'AddTag', '{{}}'::jsonb)"
        )
        st, body = http("GET", f"{base}/api/v1/analytics/automations", None, a["key"])
        rule = next((r for r in (body.get("rules") or []) if r.get("name") == "probe remembers a pricing visit"), None)
        check("C4 the rule appears in analytics/automations", st == 200 and rule is not None,
              f"http {st}")
        # revenue per sequence: a won deal with a value on a contact attributed to a campaign name
        seq = db.one(
            "INSERT INTO email_campaigns (tenant_id, name, status) "
            f"VALUES ('{a['tenant']}', 'probe-sequence-{stamp}', 'draft') RETURNING id"
        )
        pipe = db.one(f"SELECT id FROM pipelines WHERE tenant_id='{a['tenant']}' LIMIT 1")
        if not pipe:
            pipe = db.one(
                "INSERT INTO pipelines (tenant_id, name) "
                f"VALUES ('{a['tenant']}', 'probe pipeline') RETURNING id"
            )
        stage = db.one(f"SELECT id FROM pipeline_stages WHERE pipeline_id='{pipe}' LIMIT 1")
        if not stage:
            stage = db.one(
                "INSERT INTO pipeline_stages (pipeline_id, name, position) "
                f"VALUES ('{pipe}', 'probe stage', 1) RETURNING id"
            )
        db.q(
            "INSERT INTO contact_attribution (tenant_id, contact_id, utm_source, utm_campaign) "
            f"VALUES ('{a['tenant']}', '{a['contact']}', 'email', 'probe-sequence-{stamp}')"
        )
        db.q(
            "INSERT INTO opportunities (tenant_id, pipeline_id, stage_id, contact_id, name, value, currency, is_won) "
            f"VALUES ('{a['tenant']}', '{pipe}', '{stage}', '{a['contact']}', 'probe deal', 1250.00, 'USD', true)"
        )
        st, body = http("GET", f"{base}/api/v1/analytics/attribution", None, a["key"])
        row = next((r for r in (body.get("sequences") or []) if r.get("sequence") == f"probe-sequence-{stamp}"), None)
        check("C5 attribution carries the revenue per sequence",
              st == 200 and row is not None and row.get("value_won") == 1250.0 and row.get("campaign_id") == seq,
              f"http {st} {json.dumps(row)[:140]}")
        st, body = rpc(base, a["key"], "coreswift_automation_performance", {}, ident=310)
        err, payload = tool_payload(body)
        check("C6 MCP automation_performance answers the same shape",
              not err and isinstance((payload.get("body") or {}).get("sequences"), list),
              json.dumps(payload)[:100])
        st, body = rpc(base, a["key"], "coreswift_tag_usage", {}, ident=311)
        err, payload = tool_payload(body)
        check("C7 MCP tag_usage answers", not err and isinstance((payload.get("body") or {}).get("tags"), list),
              json.dumps(payload)[:100])

        # ── D. a tag a rule names is not deletable; a free one is ─────────────────────────────
        print("\n-- D. delete refusals --")
        st, body = http("DELETE", f"{base}/api/v1/tags/{rule_tag}", None, a["key"])
        msg = json.dumps(body)
        check("D1 deleting a tag a RULE names is refused, and the rule is named",
              st == 409 and "probe remembers a pricing visit" in msg, f"http {st} {msg[:160]}")
        st, body = rpc(base, a["key"], "coreswift_delete_tag", {"tag_id": rule_tag}, ident=320)
        err, payload = tool_payload(body)
        check("D2 the MCP delete_tag refuses for the same reason",
              err and "probe remembers a pricing visit" in json.dumps(payload), json.dumps(payload)[:160])
        free = ids["Visited: Demo"]
        st, body = http("DELETE", f"{base}/api/v1/tags/{free}", None, a["key"])
        check("D3 a tag nothing references deletes 200", st == 200, f"http {st} {json.dumps(body)[:120]}")

        # ── E. scoping, both directions ────────────────────────────────────────────────────────
        print("\n-- E. scoping both directions --")
        st, body = http("GET", f"{base}/api/v1/tags", None, b["key"])
        names_b = [t.get("name") for t in (body if isinstance(body, list) else body.get("tags") or [])]
        check("E1 workspace B's list has NONE of A's tags",
              st == 200 and not any(n in names_b for n in VOCAB), f"http {st} {names_b[:5]}")
        st, body = http("PATCH", f"{base}/api/v1/tags/{roof}", {"name": "hijacked"}, b["key"])
        check("E2 B cannot rename A's tag (404, not a silent success)", st == 404, f"http {st} {json.dumps(body)[:120]}")
        st, body = http("POST", f"{base}/api/v1/contacts/{a['contact']}/tags", {"tag_id": roof}, b["key"])
        check("E3 B cannot tag A's contact (404)", st == 404, f"http {st} {json.dumps(body)[:120]}")
        st, body = http("POST", f"{base}/api/v1/contacts/{b['contact']}/tags", {"tag_id": roof}, b["key"])
        check("E4 B cannot apply A's tag to B's own contact (404)", st == 404, f"http {st} {json.dumps(body)[:120]}")
        st, body = http("DELETE", f"{base}/api/v1/tags/{ids['Lifecycle: Lead']}", None, b["key"])
        check("E5 B cannot delete A's tag (404)", st == 404, f"http {st} {json.dumps(body)[:120]}")
        st, body = http("GET", f"{base}/api/v1/tags", None, a["key"])
        names_a = [t.get("name") for t in (body if isinstance(body, list) else body.get("tags") or [])]
        check("E6 A's tags are untouched by B's attempts",
              "hijacked" not in names_a and "Lifecycle: Lead" in names_a, f"{len(names_a)} tags")

        # ── F. role gate ───────────────────────────────────────────────────────────────────────
        print("\n-- F. read-only key --")
        st, body = http("GET", f"{base}/api/v1/analytics/tags", None, a["ro_key"])
        check("F1 a read_only key reads analytics", st == 200, f"http {st}")
        st, body = http("POST", f"{base}/api/v1/tags", {"name": "Source: Forbidden"}, a["ro_key"])
        check("F2 a read_only key cannot create a tag", st == 403 and "read-only" in json.dumps(body),
              f"http {st} {json.dumps(body)[:120]}")
        st, body = http("DELETE", f"{base}/api/v1/tags/{ids['Lifecycle: Customer']}", None, a["ro_key"])
        check("F3 a read_only key cannot delete a tag", st == 403, f"http {st} {json.dumps(body)[:120]}")
    finally:
        print("\n== cleanup ==")
        db.q(f"DELETE FROM tenants WHERE probe_harness = '{HARNESS}'")
        left = db.one(f"SELECT count(*) FROM tenants WHERE probe_harness = '{HARNESS}'")
        orphans = db.one(
            "SELECT count(*) FROM users u LEFT JOIN tenants t ON t.id = u.tenant_id "
            f"WHERE u.email LIKE 'probe-ta-{stamp}%' OR u.email LIKE 'probe-tb-{stamp}%'"
        )
        check("Z1 no probe workspace left behind", left == "0", f"left={left}")
        check("Z2 no probe user left behind", orphans == "0", f"left={orphans}")

    print(f"\n== RESULT: {len(PASS)} passed, {len(FAIL)} failed ==")
    for f in FAIL:
        print("  FAILED:", f)
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
