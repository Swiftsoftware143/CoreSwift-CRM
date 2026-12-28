#!/usr/bin/env python3
"""Campaign step editing — live acceptance (kanban t_975b9a01, Giraudy CEO report 2026-12-27).

Proves, against the running container and its real database, that a campaign step can be edited
after creation through every door a caller reaches for, and that no door answers 200 for a write
it ignored:

  1. CREATE -> EDIT -> READ BACK   POST /api/campaigns with a step, then
                                   PATCH /api/campaigns/{id}/steps/{step_id} with {body}: 200,
                                   the response is the updated step, and GET /api/campaigns/{id}
                                   reads the new body back.
  2. PUT IS THE SAME WRITE         PUT /api/campaigns/{id}/steps/{step_id} with {subject}: 200,
                                   read-back shows the new subject and the earlier body kept.
  3. STEPS IN THE CAMPAIGN PATCH   PATCH /api/campaigns/{id} {"steps": [{id, body}]} actually
                                   applies (used to answer 200 and drop it), and the answer's
                                   `steps` carry the change. A FULL step object copied from GET
                                   (with campaign_id / phase / delay_anchor / created_at) works too.
  4. NEVER 200 AN IGNORED WRITE    an unknown field on the campaign PATCH or the step PATCH is
                                   refused 4xx naming it; an unknown step id inside the campaign
                                   PATCH is refused and leaves the campaign untouched; a step of a
                                   DIFFERENT campaign of the same workspace cannot be edited
                                   through the wrong campaign's path or its `steps` array.
  5. TENANCY                       another workspace gets 404 on the campaign-scoped step PATCH,
                                   on the campaign PATCH, and on the unscoped step PATCH.
  6. API KEY DOOR                  the same edit works with a REAL issued workspace key through
                                   /api/agent/campaigns/{id}/steps/{step_id}, read back changed.
  7. MCP DOOR                      a workspace key's tools/list names coreswift_update_campaign_step
                                   and coreswift_update_campaign; the step tool edits the body and
                                   a read-back shows it; coreswift_update_campaign renames the
                                   campaign; a read_only key is offered neither.

Probe fixtures live in two PROBE workspaces (`probe_harness = 't_975b9a01'`, slug probe-cse-*),
deleted at the end unless --keep.

    python3 scripts/campaign-step-edit-acceptance.py
    python3 scripts/campaign-step-edit-acceptance.py --base https://coreswiftcrm.com
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid
from urllib.parse import unquote, urlparse

HARNESS = "t_975b9a01"
PASS: list[str] = []
FAIL: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> bool:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))
    return ok


def msg(body) -> str:
    if isinstance(body, dict):
        return str(body.get("message") or body.get("error") or "")[:200]
    return str(body)[:200]


class Db:
    def __init__(self, container: str, db_container: str) -> None:
        self.url = subprocess.run(["docker", "exec", container, "printenv", "DATABASE_URL"],
                                  capture_output=True, text=True, check=True).stdout.strip()
        self.secret = subprocess.run(["docker", "exec", container, "printenv", "JWT_SECRET"],
                                     capture_output=True, text=True, check=True).stdout.strip()
        u = urlparse(self.url)
        self.user = unquote(u.username or "swift")
        self.password = unquote(u.password or "")
        self.name = unquote(u.path).lstrip("/")
        self.db_container = db_container

    def q(self, sql: str):
        # The app's own DB role is under RLS (`app.service = 'on'` is what the app sets for a
        # cross-tenant service statement); every probe statement names its tenant explicitly, so
        # the probe runs with that switch on rather than pretending to be a customer.
        sql = "SET app.service='on'; " + sql
        out = subprocess.run(
            ["docker", "exec", "-i", "-e", f"PGPASSWORD={self.password}", self.db_container,
             "psql", "-q", "-U", self.user, "-d", self.name, "-At", "-F", "\x1f", "-v",
             "ON_ERROR_STOP=1", "-c", sql],
            capture_output=True, text=True, timeout=90)
        if out.returncode != 0:
            raise SystemExit(f"SQL failed: {out.stderr.strip()[:400]}\n--- {sql[:200]}")
        return [line.split("\x1f") for line in out.stdout.splitlines() if line.strip()]

    def one(self, sql: str) -> str:
        rows = self.q(sql)
        return rows[0][0] if rows else ""

    def num(self, sql: str) -> int:
        v = self.one(sql)
        return int(v) if v not in ("", None) else 0


def b64(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(secret: str, sub: str, aid: str, role: str = "owner", ttl: int = 3600) -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + ttl,
                           "iss": "coreswift", "aud": "coreswift-api"},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(secret.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def http(method, url, body=None, token=None, timeout=40):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    req.add_header("User-Agent", "coreswift-campaign-step-edit-acceptance/1")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            raw = r.read().decode()
            try:
                return r.status, (json.loads(raw) if raw else {})
            except ValueError:
                return r.status, raw
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, (json.loads(raw) if raw else {})
        except ValueError:
            return e.code, {"raw": raw}


def rpc(base: str, token: str, method: str, params=None, ident: int = 1):
    payload = {"jsonrpc": "2.0", "id": ident, "method": method}
    if params is not None:
        payload["params"] = params
    return http("POST", f"{base}/api/mcp", payload, token)


def tool(base: str, token: str, name: str, args: dict):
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


def get_campaign(base: str, token: str, cid: str) -> dict:
    st, body = http("GET", f"{base}/api/campaigns/{cid}", token=token)
    return body if st == 200 and isinstance(body, dict) else {}


def get_step(base: str, token: str, cid: str, sid: str) -> dict:
    for s in get_campaign(base, token, cid).get("steps") or []:
        if s.get("id") == sid:
            return s
    return {}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    ap.add_argument("--container", default="coreswiftcrm")
    ap.add_argument("--db-container", default="swift-postgres")
    ap.add_argument("--keep", action="store_true")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    db = Db(args.container, args.db_container)
    stamp = str(int(time.time()))[-7:]
    tenants: list[str] = []

    print(f"== Campaign step editing — live acceptance @ {base} ({stamp})")
    st, _ = http("GET", f"{base}/api/ready")
    if st != 200:
        print(f"FAIL  app is not ready: /api/ready answered {st}")
        return 1

    def new_probe(tag: str) -> dict:
        slug = f"probe-cse-{tag}-{stamp}"
        tid = db.one(
            "INSERT INTO tenants (name, slug, probe_harness) "
            f"VALUES ('Campaign step edit probe {tag} {stamp}', '{slug}', '{HARNESS}') RETURNING id")
        tenants.append(tid)
        uid = db.one(
            "INSERT INTO users (tenant_id, email, password_hash, name) "
            f"VALUES ('{tid}', 'probe-cse-{tag}-{stamp}@example.invalid', 'x', 'Probe Owner') RETURNING id")
        # A top plan so the campaigns module is entitled, and a chosen public address so the
        # campaign builder's own guard (require_address) lets a campaign be created.
        plan = db.one("SELECT id FROM plans WHERE slug = 'agency'")
        if plan:
            db.q(
                "INSERT INTO plan_lines (tenant_id, plan_id, plan_slug, price_monthly, price_yearly, "
                f"billing_cycle, started_at) VALUES ('{tid}', '{plan}', 'agency', 0, 0, 'monthly', now())"
            )
        db.q(
            "INSERT INTO calendar_hosts (tenant_id, subdomain, confirmed_at) "
            f"VALUES ('{tid}', '{slug}', now())"
        )
        return {"tenant": tid, "user": uid, "token": jwt(db.secret, uid, tid)}

    A = new_probe("a")
    B = new_probe("b")
    print(f"probe A {A['tenant']}   probe B {B['tenant']}")

    def create_campaign(tag: str, body_text: str) -> tuple[str, str]:
        st, body = http("POST", f"{base}/api/campaigns", {
            "name": f"Probe sequence {tag} {stamp}",
            "steps": [{"template_name": f"probe-{tag}", "subject": f"Probe subject {tag}",
                       "body": body_text, "delay_days": 0}],
        }, A["token"])
        if st not in (200, 201) or not isinstance(body, dict):
            return "", ""
        cid = (body.get("campaign") or {}).get("id") or ""
        steps = body.get("steps") or []
        if not cid or not steps:
            return "", ""
        return cid, steps[0]["id"]

    try:
        # ── 1. create -> edit step body -> read back ──────────────────────────────────────────
        cid, sid = create_campaign("one", "Original body before edit")
        check("1a POST /api/campaigns creates a campaign with one step", bool(cid and sid),
              f"{cid[:8]} {sid[:8]}")
        if not (cid and sid):
            return 1
        st, body = http("PATCH", f"{base}/api/campaigns/{cid}/steps/{sid}",
                        {"body": "Edited body via campaign-scoped PATCH"}, A["token"])
        check("1b PATCH /api/campaigns/{id}/steps/{step_id} answers 200 (was 404)",
              st == 200, f"{st} {msg(body)}")
        check("1c the answer is the updated step with the new body",
              isinstance(body, dict) and body.get("body") == "Edited body via campaign-scoped PATCH",
              str(body.get("body") if isinstance(body, dict) else body)[:60])
        rb = get_step(base, A["token"], cid, sid)
        check("1d read-back GET /api/campaigns/{id} shows the changed body",
              rb.get("body") == "Edited body via campaign-scoped PATCH", rb.get("body", "")[:60])

        # ── 2. PUT is the same write ───────────────────────────────────────────────────────────
        st, body = http("PUT", f"{base}/api/campaigns/{cid}/steps/{sid}",
                        {"subject": "Edited subject via PUT"}, A["token"])
        check("2a PUT /api/campaigns/{id}/steps/{step_id} answers 200", st == 200,
              f"{st} {msg(body)}")
        rb = get_step(base, A["token"], cid, sid)
        check("2b read-back shows the PUT subject and keeps the earlier body",
              rb.get("subject") == "Edited subject via PUT"
              and rb.get("body") == "Edited body via campaign-scoped PATCH",
              f"{rb.get('subject')} / {rb.get('body', '')[:30]}")

        # ── 3. steps in the campaign PATCH actually apply ──────────────────────────────────────
        st, body = http("PATCH", f"{base}/api/campaigns/{cid}",
                        {"steps": [{"id": sid, "body": "Edited through campaign PATCH"}]},
                        A["token"])
        check("3a PATCH /api/campaigns/{id} with steps:[{id,body}] answers 200", st == 200,
              f"{st} {msg(body)}")
        ans_steps = (body.get("steps") if isinstance(body, dict) else None) or []
        check("3b the answer's steps carry the new body",
              any(s.get("id") == sid and s.get("body") == "Edited through campaign PATCH"
                  for s in ans_steps), str(ans_steps)[:100])
        rb = get_step(base, A["token"], cid, sid)
        check("3c read-back shows the campaign-PATCH edit (was silently ignored)",
              rb.get("body") == "Edited through campaign PATCH", rb.get("body", "")[:60])

        # full step object copied from GET, with a changed body
        full = get_step(base, A["token"], cid, sid)
        full["body"] = "Edited with the full step object"
        st, body = http("PATCH", f"{base}/api/campaigns/{cid}", {"steps": [full]}, A["token"])
        rb = get_step(base, A["token"], cid, sid)
        check("3d a FULL step object (campaign_id/phase/delay_anchor/created_at echoed) applies",
              st == 200 and rb.get("body") == "Edited with the full step object",
              f"{st} {rb.get('body', '')[:50]} {msg(body)}")

        # ── 4. never 200 an ignored write ──────────────────────────────────────────────────────
        st, body = http("PATCH", f"{base}/api/campaigns/{cid}",
                        {"steps_typo": [{"id": sid, "body": "nope"}]}, A["token"])
        check("4a an unknown field on the campaign PATCH is refused 4xx, not 200-ignored",
              st in (400, 422), f"{st} {msg(body)}")
        st, body = http("PATCH", f"{base}/api/campaigns/{cid}/steps/{sid}",
                        {"bodyy": "nope"}, A["token"])
        check("4b an unknown field on the step PATCH is refused 4xx", st in (400, 422),
              f"{st} {msg(body)}")
        st, body = http("PATCH", f"{base}/api/campaigns/{cid}/steps/{sid}",
                        {"phase": "post_booking"}, A["token"])
        check("4c phase is not silently accepted as an editable field", st in (400, 422),
              f"{st} {msg(body)}")

        # unknown step id inside the campaign PATCH
        before = get_step(base, A["token"], cid, sid).get("body", "")
        st, body = http("PATCH", f"{base}/api/campaigns/{cid}",
                        {"name": f"Should not rename {stamp}",
                         "steps": [{"id": str(uuid.uuid4()), "body": "ghost"}]}, A["token"])
        after = get_campaign(base, A["token"], cid)
        check("4d an unknown step id in the campaign PATCH is refused and nothing is written",
              st in (400, 404) and after.get("campaign", {}).get("name", "").startswith("Probe sequence")
              and get_step(base, A["token"], cid, sid).get("body", "") == before,
              f"{st} {msg(body)}")

        # a step of a sibling campaign cannot be edited through the wrong campaign's path
        cid2, sid2 = create_campaign("two", "Second campaign body")
        st, body = http("PATCH", f"{base}/api/campaigns/{cid2}/steps/{sid}",
                        {"body": "cross-campaign"}, A["token"])
        check("4e a step of another campaign answers 404 on the wrong campaign's step path",
              st == 404 and get_step(base, A["token"], cid, sid).get("body", "") == before,
              f"{st} {msg(body)}")
        st, body = http("PATCH", f"{base}/api/campaigns/{cid2}",
                        {"steps": [{"id": sid, "body": "cross-campaign"}]}, A["token"])
        check("4f a foreign step id in another campaign's steps array is refused",
              st in (400, 404)
              and get_step(base, A["token"], cid, sid).get("body", "") == before,
              f"{st} {msg(body)}")

        # ── 5. tenancy ─────────────────────────────────────────────────────────────────────────
        for label, (m, path, payload) in {
            "5a another workspace is refused the campaign-scoped step PATCH":
                ("PATCH", f"/api/campaigns/{cid}/steps/{sid}", {"body": "other tenant"}),
            "5b another workspace is refused the campaign PATCH":
                ("PATCH", f"/api/campaigns/{cid}", {"name": "other tenant rename"}),
            "5c another workspace is refused the unscoped step PATCH":
                ("PATCH", f"/api/campaigns/steps/{sid}", {"body": "other tenant"}),
        }.items():
            st, body = http(m, f"{base}{path}", payload, B["token"])
            check(label, st == 404, f"{st} {msg(body)}")
        check("5d workspace A's step is untouched by the refusals",
              get_step(base, A["token"], cid, sid).get("body", "") == before)

        # ── 6. API key door (/api/agent/...) ───────────────────────────────────────────────────
        ka = mint_key(db, A["tenant"], "workspace", A["user"], f"probe-ws-a-{stamp}")
        kro = mint_key(db, A["tenant"], "read_only", A["user"], f"probe-ro-a-{stamp}")
        st, body = http("PATCH", f"{base}/api/agent/campaigns/{cid}/steps/{sid}",
                        {"body": "Edited by API key through the agent door"}, ka)
        check("6a an issued workspace key edits the step through /api/agent (200)", st == 200,
              f"{st} {msg(body)}")
        rb = get_step(base, A["token"], cid, sid)
        check("6b read-back shows the API-key edit",
              rb.get("body") == "Edited by API key through the agent door", rb.get("body", "")[:50])
        st, body = http("PATCH", f"{base}/api/agent/campaigns/{cid}/steps/{sid}",
                        {"body": "read-only cannot"}, kro)
        check("6c a read_only key is refused the step edit", st in (403, 404),
              f"{st} {msg(body)}")
        check("6d the read_only refusal left the body as it was",
              get_step(base, A["token"], cid, sid).get("body", "")
              == "Edited by API key through the agent door")

        # ── 7. MCP door ────────────────────────────────────────────────────────────────────────
        names_ws = tool_names(base, ka)
        names_ro = tool_names(base, kro)
        check("7a a workspace key's tools/list names the two campaign editors",
              "coreswift_update_campaign_step" in names_ws and "coreswift_update_campaign" in names_ws,
              f"total={len(names_ws)}")
        check("7b a read_only key is offered neither campaign editor",
              "coreswift_update_campaign_step" not in names_ro
              and "coreswift_update_campaign" not in names_ro)
        err, out = tool(base, ka, "coreswift_update_campaign_step",
                        {"campaign_id": cid, "step_id": sid, "body": "Edited by MCP"})
        check("7c coreswift_update_campaign_step edits the step", not err,
              json.dumps(out)[:120])
        rb = get_step(base, A["token"], cid, sid)
        check("7d read-back shows the MCP edit", rb.get("body") == "Edited by MCP",
              rb.get("body", "")[:50])
        err, out = tool(base, ka, "coreswift_update_campaign",
                        {"id": cid, "name": f"Renamed by MCP {stamp}"})
        got_name = get_campaign(base, A["token"], cid).get("campaign", {}).get("name", "")
        check("7e coreswift_update_campaign renames the campaign and read-back shows it",
              not err and got_name == f"Renamed by MCP {stamp}", f"{err} {got_name} {msg(out)}")
        kb = mint_key(db, B["tenant"], "workspace", B["user"], f"probe-ws-b-{stamp}")
        err, out = tool(base, kb, "coreswift_update_campaign_step",
                        {"campaign_id": cid, "step_id": sid, "body": "foreign MCP"})
        check("7f another workspace's key cannot edit this step through MCP (refused)",
              err and ("not_found" in json.dumps(out) or "404" in json.dumps(out)),
              f"{err} {json.dumps(out)[:120]}")
        check("7g the foreign MCP attempt left the body as it was",
              get_step(base, A["token"], cid, sid).get("body", "") == "Edited by MCP")

    finally:
        print(f"\n== {len(PASS)} passed, {len(FAIL)} failed")
        if FAIL:
            print("FAILED: " + "; ".join(FAIL))
        if not args.keep:
            for tid in tenants:
                db.q(f"DELETE FROM email_campaign_enrollments WHERE campaign_id IN "
                     f"(SELECT id FROM email_campaigns WHERE tenant_id='{tid}')")
                db.q(f"DELETE FROM email_campaign_steps WHERE campaign_id IN "
                     f"(SELECT id FROM email_campaigns WHERE tenant_id='{tid}')")
                db.q(f"DELETE FROM email_campaigns WHERE tenant_id='{tid}'")
                db.q(f"DELETE FROM personal_api_keys WHERE tenant_id='{tid}'")
                db.q(f"DELETE FROM calendar_hosts WHERE tenant_id='{tid}'")
                db.q(f"DELETE FROM plan_lines WHERE tenant_id='{tid}'")
                db.q(f"DELETE FROM users WHERE tenant_id='{tid}'")
                db.q(f"DELETE FROM tenants WHERE id='{tid}'")
            left = db.num(f"SELECT count(*) FROM tenants WHERE id IN "
                          f"({','.join(chr(39) + t + chr(39) for t in tenants)})")
            print(f"residue: probe tenants left = {left}")
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
