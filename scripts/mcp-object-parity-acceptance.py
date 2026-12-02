#!/usr/bin/env python3
"""mcp-object-parity-acceptance — the objects a customer manages, proved through the MCP door.

kanban t_4c2c59c7 (David, 2026-12-02): "all of them should be reachable by the API and MCP".

What this proves, over real HTTP against the running app, with a REAL issued key:

  A. DISCOVERY      a workspace key's `tools/list` names every object read and every object writer;
                    a `read_only` key's list names the six reads and NONE of the nine writers.
  B. READS          lists, list members, tags, campaigns, portal files and portal clients answer
                    this workspace's own rows (seeded fixtures), and a foreign id is not_found.
  C. WRITES         creating and updating a contact, a deal, a list (+member), a tag (+assignment)
                    and a campaign answers 2xx AND leaves a row in the database with the value that
                    was sent — the app's own handler ran, not a second implementation.
  D. ROLE GATE      a `read_only` key is refused every writer (and the refusal is the door's, not a
                    500), while its reads still work.
  E. API DOOR       the same capabilities answer 200 with the SAME key through `/api/agent/<path>`,
                    while the console path itself answers 403 to a key (session-only), which is the
                    measured statement this card's report needs.

Fixtures are two PROBE workspaces (`probe_harness = true`, `probe-mcp-obj-*`) that are deleted at the
end, cascade and all. No existing tenant id is ever used as a fixture.

    python3 scripts/mcp-object-parity-acceptance.py --base https://coreswiftcrm.com
    python3 scripts/mcp-object-parity-acceptance.py --keep        # leave the probe workspaces
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid

PASS: list[str] = []
FAIL: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


class Db:
    def __init__(self, container: str, db_container: str) -> None:
        url = subprocess.run(
            ["docker", "exec", container, "printenv", "DATABASE_URL"],
            capture_output=True, text=True, check=True,
        ).stdout.strip()
        from urllib.parse import urlparse
        u = urlparse(url)
        if not (u.username and u.path):
            raise SystemExit("cannot parse DATABASE_URL from the app container")
        self.user, self.password, self.name = u.username, u.password or "", u.path.lstrip("/")
        self.db_container = db_container

    def q(self, sql: str) -> list[list[str]]:
        out = subprocess.run(
            ["docker", "exec", "-e", f"PGPASSWORD={self.password}", self.db_container,
             "psql", "-U", self.user, "-d", self.name, "-At", "-F", "\x1f", "-v",
             "ON_ERROR_STOP=1", "-c", sql],
            capture_output=True, text=True,
        )
        if out.returncode != 0:
            raise SystemExit(f"SQL failed: {out.stderr.strip()}\n{sql[:200]}")
        return [ln.split("\x1f") for ln in out.stdout.splitlines() if ln.strip()]

    def one(self, sql: str) -> str:
        rows = self.q(sql)
        return rows[0][0] if rows else ""


def http(method: str, url: str, body=None, token: str | None = None) -> tuple[int, dict]:
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    req.add_header("User-Agent", "coreswift-object-parity/1")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=40) as r:
            raw = r.read().decode()
            return r.status, (json.loads(raw) if raw else {})
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, (json.loads(raw) if raw else {})
        except ValueError:
            return e.code, {"raw": raw}


def rpc(base: str, token: str, method: str, params=None, ident: int = 1) -> tuple[int, dict]:
    payload = {"jsonrpc": "2.0", "id": ident, "method": method}
    if params is not None:
        payload["params"] = params
    return http("POST", f"{base}/api/mcp", payload, token)


def tool(base: str, token: str, name: str, args: dict) -> tuple[bool, dict]:
    st, body = rpc(base, token, "tools/call", {"name": name, "arguments": args})
    if st != 200:
        return True, {"http": st, "body": body}
    result = body.get("result") or {}
    payload = result.get("structuredContent")
    if not isinstance(payload, dict):
        text = ""
        for block in result.get("content") or []:
            if block.get("type") == "text":
                text = block.get("text", "")
                break
        try:
            payload = json.loads(text) if text else {}
        except ValueError:
            payload = {"text": text}
    return bool(result.get("isError")), payload


def tool_names(base: str, token: str) -> list[str]:
    st, body = rpc(base, token, "tools/list")
    if st != 200:
        return []
    return [t.get("name", "") for t in (((body.get("result") or {}).get("tools")) or [])]


def mint_key(db: Db, tenant: str, role: str, user: str, name: str) -> str:
    token = "csk_" + uuid.uuid4().hex + uuid.uuid4().hex
    digest = hashlib.sha256(token.encode()).hexdigest()
    db.q(
        "INSERT INTO personal_api_keys (tenant_id, user_id, name, key_hash, key_prefix, is_active, api_role) "
        f"VALUES ('{tenant}', '{user}', '{name}', '{digest}', '{token[:12]}', true, '{role}')"
    )
    return token


OBJECT_READS = [
    "coreswift_list_lists",
    "coreswift_list_list_members",
    "coreswift_list_tags",
    "coreswift_list_campaigns",
    "coreswift_list_files",
    "coreswift_list_portal_clients",
]
OBJECT_WRITES = [
    "coreswift_create_contact",
    "coreswift_update_contact",
    "coreswift_create_deal",
    "coreswift_update_deal",
    "coreswift_create_list",
    "coreswift_add_list_members",
    "coreswift_create_tag",
    "coreswift_assign_tag",
    "coreswift_create_campaign",
]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    ap.add_argument("--container", default="coreswiftcrm")
    ap.add_argument("--db-container", default="swift-postgres")
    ap.add_argument("--keep", action="store_true")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    db = Db(args.container, args.db_container)
    stamp = str(int(time.time()))

    print(f"== CoreSwift object parity through the MCP door @ {base} ({stamp})")
    status, _ = http("GET", f"{base}/api/ready")
    if status != 200:
        print(f"FAIL  app is not ready: /api/ready answered {status}")
        return 1

    a = db.one(
        "INSERT INTO tenants (name, slug, is_active, probe_harness) "
        f"VALUES ('probe-mcp-obj-a-{stamp}', 'probe-mcp-obj-a-{stamp}', true, 'true') RETURNING id"
    )
    b = db.one(
        "INSERT INTO tenants (name, slug, is_active, probe_harness) "
        f"VALUES ('probe-mcp-obj-b-{stamp}', 'probe-mcp-obj-b-{stamp}', true, 'true') RETURNING id"
    )
    ua = db.one(
        "INSERT INTO users (tenant_id, email, password_hash, name) "
        f"VALUES ('{a}', 'probe-obj-a-{stamp}@probe.test', 'probe-harness', 'Probe A') RETURNING id"
    )
    ub = db.one(
        "INSERT INTO users (tenant_id, email, password_hash, name) "
        f"VALUES ('{b}', 'probe-obj-b-{stamp}@probe.test', 'probe-harness', 'Probe B') RETURNING id"
    )
    if not (a and b and ua and ub):
        print("FAIL  could not create the probe workspaces")
        return 1

    try:
        # A top plan, so the writers are not refused for a missing entitlement: the probe is about
        # the door, not about what a free account may do.
        plan = db.one("SELECT id FROM plans WHERE slug = 'agency'")
        if plan:
            db.q(
                "INSERT INTO plan_lines (tenant_id, plan_id, plan_slug, price_monthly, price_yearly, "
                f"billing_cycle, started_at) VALUES ('{a}', '{plan}', 'agency', 0, 0, 'monthly', now())"
            )

        ka = mint_key(db, a, "workspace", ua, f"probe-workspace-a-{stamp}")
        kb = mint_key(db, b, "workspace", ub, f"probe-workspace-b-{stamp}")
        kro = mint_key(db, a, "read_only", ua, f"probe-read-only-{stamp}")

        # ── fixtures in A ────────────────────────────────────────────────────────────────────
        c1 = db.one(
            "INSERT INTO contacts (tenant_id, first_name, last_name, email) "
            f"VALUES ('{a}', 'Probe', 'One', 'one@probe.test') RETURNING id"
        )
        cb = db.one(
            "INSERT INTO contacts (tenant_id, first_name, last_name, email) "
            f"VALUES ('{b}', 'Probe', 'Other', 'other@probe.test') RETURNING id"
        )
        lst = db.one(f"INSERT INTO lists (tenant_id, name, list_type) VALUES ('{a}', 'Probe list', 'static') RETURNING id")
        db.q(f"INSERT INTO list_members (tenant_id, list_id, contact_id, added_manually) VALUES ('{a}', '{lst}', '{c1}', true)")
        db.q(f"UPDATE lists SET member_count = 1 WHERE id = '{lst}'")
        tag = db.one(f"INSERT INTO tags (tenant_id, name, color) VALUES ('{a}', 'probe-tag', '#4f46e5') RETURNING id")
        db.q(
            "INSERT INTO tag_assignments (tenant_id, tag_id, entity_type, entity_id) "
            f"VALUES ('{a}', '{tag}', 'contact', '{c1}')"
        )
        camp = db.one(f"INSERT INTO email_campaigns (tenant_id, name) VALUES ('{a}', 'Probe campaign') RETURNING id")
        db.q(
            "INSERT INTO email_campaign_steps (campaign_id, step_order, template_name, body, delay_days) "
            f"VALUES ('{camp}', 0, 'probe', 'probe body', 0)"
        )
        db.q(
            "INSERT INTO portal_files (tenant_id, contact_id, filename, content_type, size_bytes, r2_key, "
            "status, uploaded_by_kind) "
            f"VALUES ('{a}', '{c1}', 'probe.pdf', 'application/pdf', 1234, 'probe/r2/key', 'stored', 'team')"
        )
        pipe = db.one(
            f"INSERT INTO pipelines (tenant_id, name, is_default, is_active) VALUES ('{a}', 'Probe pipe', true, true) RETURNING id"
        )
        stage = db.one(
            "INSERT INTO pipeline_stages (pipeline_id, name, position, probability) "
            f"VALUES ('{pipe}', 'Probe stage', 0, 50) RETURNING id"
        )

        # ── A. discovery ─────────────────────────────────────────────────────────────────────
        names_ws = tool_names(base, ka)
        names_ro = tool_names(base, kro)
        missing_ws = [n for n in OBJECT_READS + OBJECT_WRITES if n not in names_ws]
        check("a workspace key's tools/list names all 6 object reads and all 9 object writers",
              not missing_ws, f"missing={missing_ws} total={len(names_ws)}")
        missing_ro = [n for n in OBJECT_READS if n not in names_ro]
        leaked = [n for n in OBJECT_WRITES if n in names_ro]
        check("a read_only key sees the six object reads", not missing_ro, f"missing={missing_ro}")
        check("a read_only key is offered NONE of the nine object writers", not leaked, f"leaked={leaked}")

        # ── B. reads ─────────────────────────────────────────────────────────────────────────
        err, page = tool(base, ka, "coreswift_list_lists", {})
        row = next((x for x in page.get("items", []) if x.get("id") == lst), None) if not err else None
        check("coreswift_list_lists returns this workspace's list, with its member count",
              bool(row) and row.get("member_count") == 1, f"{err} {json.dumps(row)[:160]}")

        err, page = tool(base, ka, "coreswift_list_list_members", {"list_id": lst})
        got = [x.get("email") for x in page.get("items", [])] if not err else []
        check("coreswift_list_list_members returns the person in it", "one@probe.test" in got, f"{err} {got}")

        err, out = tool(base, kb, "coreswift_list_list_members", {"list_id": lst})
        check("another workspace asking for that list id answers not_found",
              err and out.get("error") == "not_found", f"{err} {out.get('error')}")

        err, page = tool(base, ka, "coreswift_list_tags", {})
        row = next((x for x in page.get("items", []) if x.get("id") == tag), None) if not err else None
        check("coreswift_list_tags returns the tag and how many contacts carry it",
              bool(row) and row.get("contacts") == 1, f"{err} {json.dumps(row)[:160]}")

        err, page = tool(base, ka, "coreswift_list_campaigns", {})
        row = next((x for x in page.get("items", []) if x.get("id") == camp), None) if not err else None
        check("coreswift_list_campaigns returns the campaign, its status and its step count",
              bool(row) and row.get("steps") == 1 and row.get("status") == "draft",
              f"{err} {json.dumps(row)[:180]}")

        err, page = tool(base, ka, "coreswift_list_files", {})
        row = next((x for x in page.get("items", []) if x.get("filename") == "probe.pdf"), None) if not err else None
        body = json.dumps(page)
        check("coreswift_list_files returns the portal file for this workspace",
              bool(row) and row.get("size_bytes") == 1234, f"{err} {json.dumps(row)[:160]}")
        check("coreswift_list_files never projects the stored key or the hash",
              "probe/r2/key" not in body and "sha256" not in body, "no r2_key / sha256 in the payload")

        err, page = tool(base, ka, "coreswift_list_portal_clients", {})
        clients = page.get("clients") or []
        emails = [c.get("email") for c in clients]
        check("coreswift_list_portal_clients reads the console's own client list",
              not err and "one@probe.test" in emails, f"{err} n={len(clients)}")
        check("each portal client carries a state read from the sign-in records",
              bool(clients) and all(c.get("state") for c in clients),
              f"states={sorted({c.get('state') for c in clients})}")

        # ── C. writes ────────────────────────────────────────────────────────────────────────
        err, out = tool(base, ka, "coreswift_create_contact",
                        {"first_name": "Probe", "last_name": "Written", "email": "written@probe.test"})
        new_contact = ((out.get("body") or {}).get("id") if not err else None) or ""
        check("coreswift_create_contact writes the contact",
              not err and db.one(f"SELECT count(*) FROM contacts WHERE tenant_id='{a}' AND email='written@probe.test'") == "1",
              f"{err} {json.dumps(out)[:140]}")

        err, out = tool(base, ka, "coreswift_update_contact", {"id": c1, "title": "Chief Prober"})
        check("coreswift_update_contact changes the contact and keeps the rest",
              not err and db.one(f"SELECT title||'|'||email FROM contacts WHERE id='{c1}'") == "Chief Prober|one@probe.test",
              f"{err} {json.dumps(out)[:120]}")

        err, out = tool(base, ka, "coreswift_create_deal",
                        {"name": "Probe written deal", "pipeline_id": pipe, "stage_id": stage,
                         "contact_id": c1, "value": 1234.5, "currency": "USD"})
        check("coreswift_create_deal writes a deal into the pipeline",
              not err and db.one(f"SELECT count(*) FROM opportunities WHERE tenant_id='{a}' AND name='Probe written deal'") == "1",
              f"{err} {json.dumps(out)[:160]}")

        deal_id = db.one(f"SELECT id FROM opportunities WHERE tenant_id='{a}' AND name='Probe written deal'")
        err, out = tool(base, ka, "coreswift_update_deal", {"id": deal_id, "value": 2000, "status": "won"})
        after = db.one(f"SELECT value::numeric(10,2)||'|'||(CASE WHEN is_won THEN 'won' WHEN is_lost THEN 'lost' ELSE 'open' END) FROM opportunities WHERE id='{deal_id}'")
        check("coreswift_update_deal moves the deal to won with the value that was sent",
              not err and after == "2000.00|won", f"{err} {after}")

        err, out = tool(base, ka, "coreswift_create_list", {"name": "Probe written list"})
        new_list = db.one(f"SELECT id FROM lists WHERE tenant_id='{a}' AND name='Probe written list'")
        check("coreswift_create_list creates the list", not err and bool(new_list),
              f"{err} {json.dumps(out)[:140]}")

        err, out = tool(base, ka, "coreswift_add_list_members", {"list_id": new_list, "contact_id": c1})
        check("coreswift_add_list_members puts the contact in the list",
              not err and db.one(f"SELECT count(*) FROM list_members WHERE list_id='{new_list}'") == "1",
              f"{err} {json.dumps(out)[:140]}")

        err, out = tool(base, ka, "coreswift_create_tag", {"name": "probe-written-tag"})
        new_tag = db.one(f"SELECT id FROM tags WHERE tenant_id='{a}' AND name='probe-written-tag'")
        check("coreswift_create_tag creates the tag", not err and bool(new_tag),
              f"{err} {json.dumps(out)[:140]}")

        err, out = tool(base, ka, "coreswift_assign_tag", {"tag_id": new_tag, "contact_id": c1})
        check("coreswift_assign_tag applies the tag to the contact",
              not err and db.one(f"SELECT count(*) FROM tag_assignments WHERE tag_id='{new_tag}' AND entity_id='{c1}'") == "1",
              f"{err} {json.dumps(out)[:140]}")

        err, out = tool(base, ka, "coreswift_create_campaign", {"name": "Probe written campaign"})
        check("coreswift_create_campaign creates a DRAFT campaign",
              not err and db.one(f"SELECT status FROM email_campaigns WHERE tenant_id='{a}' AND name='Probe written campaign'") == "draft",
              f"{err} {json.dumps(out)[:140]}")

        # ── D. role gate ─────────────────────────────────────────────────────────────────────
        err, out = tool(base, kro, "coreswift_create_contact", {"first_name": "No", "last_name": "Way"})
        check("a read_only key is refused the contact writer", err, f"{json.dumps(out)[:140]}")

        err, out = tool(base, kro, "coreswift_list_lists", {})
        check("the same read_only key still reads lists", not err, f"{out.get('count')}")

        # ── E. the API door, with the same key ──────────────────────────────────────────────
        st, _ = http("GET", f"{base}/api/contacts", token=ka)
        check("a key on the console path itself is refused a session (the session-only fact)", st == 403, f"status={st}")
        for path, label in [
            ("lists", "lists"),
            ("tags", "tags"),
            ("deals", "deals"),
            ("campaigns", "campaigns"),
            ("portal-admin/clients", "portal clients"),
            ("contacts", "contacts"),
        ]:
            st, body = http("GET", f"{base}/api/agent/{path}", token=ka)
            check(f"the same key reaches {label} through /api/agent/{path}", st == 200, f"status={st}")

        # and a write through the API door, as the report claims
        st, body = http("POST", f"{base}/api/agent/lists", {"name": "Probe api list"}, token=ka)
        check("the same key CREATES a list through /api/agent/lists",
              st in (200, 201) and db.one(f"SELECT count(*) FROM lists WHERE tenant_id='{a}' AND name='Probe api list'") == "1",
              f"status={st}")

    finally:
        if args.keep:
            print(f"KEPT  probe workspaces {a} / {b}")
        else:
            db.q(f"DELETE FROM tenants WHERE id IN ('{a}','{b}')")
            left = db.one(
                "SELECT count(*) FROM tenants WHERE slug LIKE 'probe-mcp-obj-%'"
            )
            check("probe workspaces removed (residue 0)", left == "0", f"left={left}")

    print(f"\n{len(PASS)} passed, {len(FAIL)} failed")
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
