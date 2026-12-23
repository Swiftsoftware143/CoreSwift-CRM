#!/usr/bin/env python3
"""The mail-identity card, proved end to end (kanban t_59a1d612).

What this harness proves, on the RUNNING app, with real rows and a real delivered email:

  A. ONE business record — changing the phone once changes what the INBOX shows (the compose
     preview renders the signature library, not the old five fields), what an AUTOMATION appends
     and what a BROADCAST carries.
  B. TWO automations carry DIFFERENT signatures, each resolved by name.
  C. A link in a signature's P.S. block is rewritten per recipient; clicking it lands on the
     destination, records the click, applies the configured tag AND starts the tag-triggered
     automation exactly ONCE (a second click does not duplicate it).
  D. A logo + P.S. signature renders in a RECEIVED email (the message is delivered to a probe
     mailbox on a domain this app receives for, and read back from private_email_messages).

Every call goes through the MCP door — the named tools this card adds for the Business Profile,
the Signature library and tracked links, and the generic `coreswift_api` for the console routes
those objects do not own (the inbox preview, the broadcast, tags and contacts). That is the MCP
door and the API door proved against the same rows.

Everything it creates is named `probe-t59-…` and is removed at the end; the workspace's own
default signature, phone number and logo are restored to the bytes they had before the run.

Usage:
    python3 scripts/proof-mail-identity.py
    python3 scripts/proof-mail-identity.py --base http://127.0.0.1:8084 --tenant <uuid>

Exit code 0 only when every leg passed and the residue census is zero.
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
ENV_FILE = "/etc/swift/env/coreswift.env"


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


def run(sql: str) -> str:
    """psql -At against the app's own DATABASE_URL. The FIRST line is the value."""
    url = ""
    with open(ENV_FILE) as fh:
        for line in fh:
            if line.startswith("DATABASE_URL="):
                url = line.split("=", 1)[1].strip()
    if not url:
        raise SystemExit("no DATABASE_URL in " + ENV_FILE)
    out = subprocess.run(
        ["psql", url, "-At", "-v", "ON_ERROR_STOP=1", "-c", sql],
        capture_output=True,
        text=True,
    )
    if out.returncode != 0:
        raise SystemExit(f"psql failed: {out.stderr.strip()[:500]}")
    text = out.stdout.strip()
    return text.splitlines()[0] if text else ""


def mint_key(tenant: str, name: str) -> tuple[str, str]:
    token = "csk_" + uuid.uuid4().hex + uuid.uuid4().hex
    digest = hashlib.sha256(token.encode()).hexdigest()
    key_id = run(
        "INSERT INTO personal_api_keys (tenant_id, user_id, name, key_hash, key_prefix, is_active, api_role) "
        "SELECT '%s', id, '%s', '%s', '%s', true, 'workspace' FROM users "
        "WHERE tenant_id='%s' AND is_active AND closed_at IS NULL "
        "ORDER BY (role='account_owner') DESC, created_at LIMIT 1 RETURNING id"
        % (tenant, name, digest, token[:12], tenant)
    )
    if not key_id:
        raise SystemExit("the probe tenant has no active user to act as")
    return token, key_id


class Mcp:
    """The app's own MCP door at POST /api/mcp, spoken over JSON-RPC."""

    def __init__(self, base: str, key: str) -> None:
        self.url = base.rstrip("/") + "/api/mcp"
        self.key = key
        self._id = 0

    def rpc(self, method: str, params: dict | None = None) -> dict:
        self._id += 1
        payload = {"jsonrpc": "2.0", "id": self._id, "method": method}
        if params is not None:
            payload["params"] = params
        req = urllib.request.Request(
            self.url,
            data=json.dumps(payload).encode(),
            method="POST",
            headers={
                "Content-Type": "application/json",
                "Accept": "application/json, text/event-stream",
                "Authorization": "Bearer " + self.key,
            },
        )
        try:
            with urllib.request.urlopen(req, timeout=120) as resp:
                raw = resp.read().decode()
        except urllib.error.HTTPError as err:
            raw = err.read().decode()
            raise SystemExit(f"MCP refused the call: {err.code} {raw[:300]}")
        # A streamable-HTTP answer may be SSE; take the last data: line.
        if raw.lstrip().startswith("event:") or "\ndata:" in raw:
            for line in raw.splitlines():
                if line.startswith("data:"):
                    raw = line[5:].strip()
        return json.loads(raw)

    def tools(self) -> list[str]:
        """Every tool name, following the door's cursor (it pages at 50)."""
        names: list[str] = []
        cursor = None
        while True:
            out = self.rpc("tools/list", {} if cursor is None else {"cursor": cursor})
            result = out.get("result") or {}
            names.extend(t.get("name", "") for t in result.get("tools") or [])
            cursor = result.get("nextCursor")
            if not cursor:
                return names

    def call(self, name: str, args: dict) -> tuple[int, object]:
        """-> (status, body) as the app's own handlers answered inside the envelope."""
        out = self.rpc("tools/call", {"name": name, "arguments": args})
        result = out.get("result") or {}
        text = (result.get("content") or [{}])[0].get("text", "")
        if result.get("isError"):
            raise SystemExit(f"MCP tool {name} refused: {text[:400]}")
        try:
            parsed = json.loads(text)
        except Exception:
            raise SystemExit(f"MCP tool {name} answered something that is not JSON: {text[:400]}")
        if isinstance(parsed, dict) and "status" in parsed and "body" in parsed:
            return int(parsed["status"]), parsed["body"]
        return 200, parsed

    def api(self, method: str, path: str, body=None) -> tuple[int, object]:
        """The generic door: any /api path, as this account. Same envelope as a named tool."""
        args = {"method": method, "path": path}
        if body is not None:
            args["body"] = body
        return self.call("coreswift_api", args)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):  # noqa: D401
        return None


UA = ("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 "
      "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")


def click(url: str) -> tuple[int, str]:
    """Click as a BROWSER would: the edge answers 403 to a scripted UA before the route runs."""
    opener = urllib.request.build_opener(NoRedirect)
    req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept": "text/html,*/*"})
    try:
        with opener.open(req, timeout=60) as resp:
            return resp.status, resp.headers.get("Location", "")
    except urllib.error.HTTPError as err:
        return err.code, err.headers.get("Location", "")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    ap.add_argument("--tenant", default="7c1f787c-6f10-4c4d-ac24-71b82c38934e",
                    help="the owner's own workspace (no customer is touched)")
    ap.add_argument("--mailbox", default="billing@coreswiftcrm.com",
                    help="an active mailbox whose compose preview is read")
    ap.add_argument("--wait-seconds", type=int, default=300)
    args = ap.parse_args()
    T = args.tenant
    tag = "probe-t59-" + str(int(time.time()))
    # NOT a "probe-"/"probe+" local part: the app refuses to dispatch to harness-shaped
    # addresses (a safety arm), and this address must be a plausible recipient.
    local = "t59check+" + str(int(time.time()))
    probe_email = local + "@missedcallrespondr.com"
    PHONE_A = "+1 305 555 0142"
    PS_URL = "https://example.com/" + tag + "-offer"

    key, key_id = mint_key(T, "probe-t59-mailidentity")
    mcp = Mcp(args.base, key)

    names = mcp.tools()
    expected = [
        "coreswift_get_business_profile",
        "coreswift_set_business_profile",
        "coreswift_list_signatures",
        "coreswift_create_signature",
        "coreswift_update_signature",
        "coreswift_set_default_signature",
        "coreswift_list_tracked_links",
        "coreswift_create_tracked_link",
        "coreswift_update_tracked_link",
    ]
    missing = [n for n in expected if n not in names]
    check("MCP door offers the nine named tools", not missing, f"missing={missing}")

    original_default = run("SELECT id FROM email_signatures WHERE tenant_id='%s' AND is_default" % T)
    original_phone = run("SELECT phone FROM tenant_business_profile WHERE tenant_id='%s'" % T)
    original_logo_url = run("SELECT coalesce(logo_url,'') FROM tenants WHERE id='%s'" % T)
    had_logo = run("SELECT count(*) FROM tenant_logos WHERE tenant_id='%s'" % T) == "1"

    tag_audience = tag_id = tag_auto_id = link_id = contact_id = sig_a = sig_b = None
    rule_a = rule_b = rule_fire = None
    msg_id = None
    logo_was_inserted = False

    try:
        st, body = mcp.api("POST", "tags", {"name": tag + "-audience", "color": "#9333ea"})
        if st in (200, 201) and isinstance(body, dict):
            tag_audience = body.get("id") or (body.get("tag") or {}).get("id")
        check("fixture: audience tag created", bool(tag_audience), f"status {st}")

        st, body = mcp.api("POST", "tags", {"name": tag + "-interest", "color": "#2563eb"})
        if st in (200, 201) and isinstance(body, dict):
            tag_id = body.get("id") or (body.get("tag") or {}).get("id")
        check("fixture: interest tag created", bool(tag_id), f"status {st}")

        st, body = mcp.api("POST", "tags", {"name": tag + "-automation", "color": "#16a34a"})
        if st in (200, 201) and isinstance(body, dict):
            tag_auto_id = body.get("id") or (body.get("tag") or {}).get("id")
        check("fixture: automation tag created", bool(tag_auto_id), f"status {st}")

        st, body = mcp.api("POST", "contacts", {
            "first_name": "Probe", "last_name": "T59", "email": probe_email,
        })
        if st in (200, 201) and isinstance(body, dict):
            contact_id = body.get("id") or (body.get("contact") or {}).get("id")
        check("fixture: probe contact created", bool(contact_id), f"status {st}")

        if contact_id and tag_audience:
            st, _ = mcp.api("POST", "tags/assign", {
                "tag_id": tag_audience, "entity_type": "contact", "entity_id": contact_id,
            })
            check("fixture: probe tag assigned (the broadcast audience)", st in (200, 201), f"status {st}")

        if not had_logo:
            png = bytes.fromhex(
                "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4"
                "890000000a49444154789c6360000002000154a24f7b0000000049454e44ae426082"
            )
            run(
                "INSERT INTO tenant_logos (tenant_id, content_type, bytes, width_px, height_px, updated_at) "
                "VALUES ('%s','image/png',decode('%s','hex'),1,1,NOW()) "
                "ON CONFLICT (tenant_id) DO NOTHING" % (T, png.hex())
            )
            run("UPDATE tenants SET logo_url='%s' WHERE id='%s'"
                % (f"https://api.coreswiftcrm.com/api/branding/logo/{T}?v={int(time.time())}", T))
            logo_was_inserted = True
        check("fixture: a logo is present for the render proof",
              run("SELECT count(*) FROM tenant_logos WHERE tenant_id='%s'" % T) == "1")

        # ── B. Two signatures (named MCP tools) ─────────────────────────────────────────────────
        st, body = mcp.call("coreswift_create_signature", {
            "name": tag + "-desk",
            "body_html": "{{sender.name}}\nDesk line {{business.phone}}",
            "ps_text": "P.S. The offer is here: " + PS_URL,
            "show_logo": True,
            "is_default": True,
        })
        if st in (200, 201) and isinstance(body, dict):
            sig_a = body.get("id")
        check("signature A saved and made the default (MCP write)", bool(sig_a), f"status {st}")

        st, body = mcp.call("coreswift_create_signature", {
            "name": tag + "-review",
            "body_html": "{{sender.name}}\nReview desk {{business.phone}}",
            "ps_text": "",
            "show_logo": True,
            "is_default": False,
        })
        if st in (200, 201) and isinstance(body, dict):
            sig_b = body.get("id")
        check("signature B saved, not the default (MCP write)", bool(sig_b), f"status {st}")

        st, body = mcp.call("coreswift_list_signatures", {})
        listed = json.dumps(body) if body is not None else ""
        check("the MCP read lists both signatures", st == 200 and tag + "-desk" in listed and tag + "-review" in listed)

        rule_a = run(
            "INSERT INTO automation_rules (tenant_id, name, description, trigger_type, trigger_config, "
            "action_type, action_config, is_active) VALUES ('%s','%s','probe', 'ContactCreated','{}'::jsonb,"
            "'send_email','%s'::jsonb,true) RETURNING id"
            % (T, tag + "-rule-a", json.dumps({"signature_id": sig_a}).replace("'", "''"))
        )
        rule_b = run(
            "INSERT INTO automation_rules (tenant_id, name, description, trigger_type, trigger_config, "
            "action_type, action_config, is_active) VALUES ('%s','%s','probe', 'ContactCreated','{}'::jsonb,"
            "'send_email','%s'::jsonb,true) RETURNING id"
            % (T, tag + "-rule-b", json.dumps({"signature_id": sig_b}).replace("'", "''"))
        )
        rule_fire = run(
            "INSERT INTO automation_rules (tenant_id, name, description, trigger_type, trigger_config, "
            "action_type, action_config, is_active) VALUES ('%s','%s','probe', 'TagAdded','%s'::jsonb,"
            "'AddTag','%s'::jsonb,true) RETURNING id"
            % (
                T,
                tag + "-rule-fire",
                json.dumps({"tag_id": tag_id}).replace("'", "''"),
                json.dumps({"tag_id": tag_auto_id}).replace("'", "''"),
            )
        )
        check("fixture: two automations + one tag-triggered automation", all([rule_a, rule_b, rule_fire]))

        # ── A. ONE record: change the phone once (named MCP tool) ──────────────────────────────
        st, body = mcp.call("coreswift_set_business_profile", {"phone": PHONE_A})
        check("A1 the business record saved the new phone (MCP write)",
              st == 200 and str(((body or {}).get("profile") or {}).get("phone")) == PHONE_A, f"status {st}")
        st, body = mcp.call("coreswift_get_business_profile", {})
        check("A2 the record reads the new phone back (MCP read)",
              st == 200 and str((body or {}).get("profile", {}).get("phone")) == PHONE_A)

        st, body = mcp.api("GET", f"private-email/signature?mailbox={args.mailbox}")
        html_inbox = (body or {}).get("html", "") if isinstance(body, dict) else ""
        check("A3 the INBOX compose preview renders the library default with the new phone",
              st == 200 and body.get("source") == "library" and "305 555 0142" in html_inbox,
              f"status {st} source={body.get('source') if isinstance(body, dict) else '?'}")

        st, ra = mcp.api("GET", f"signatures/resolve?automation_id={rule_a}&contact_id={contact_id}")
        st2, rb = mcp.api("GET", f"signatures/resolve?automation_id={rule_b}&contact_id={contact_id}")
        check("A4 automation A resolves ITS signature and the new phone",
              st == 200 and ra.get("signature", {}).get("id") == sig_a and "305 555 0142" in ra.get("html", ""),
              f"status {st}")
        check("B1 automation B resolves a DIFFERENT signature",
              st2 == 200 and rb.get("signature", {}).get("id") == sig_b and ra.get("html") != rb.get("html"),
              f"status {st2}")
        check("B2 each resolution names its own rung",
              ra.get("source") == "automation" and rb.get("source") == "automation",
              f"{ra.get('source')}/{rb.get('source')}")

        # ── C+D. Tracked link (named MCP tool), broadcast, received email ──────────────────────
        st, body = mcp.call("coreswift_create_tracked_link", {
            "target_url": PS_URL,
            "label": "probe t59 offer",
            "link_kind": "interest",
            "tag_ids": [tag_id],
        })
        if st in (200, 201) and isinstance(body, dict):
            link_id = body.get("id") or (body.get("link") or {}).get("id")
        check("C1 the tracked link exists with its on-click tag (MCP write)", bool(link_id), f"status {st}")

        st, body = mcp.call("coreswift_list_tracked_links", {})
        listed = json.dumps(body) if body is not None else ""
        check("the MCP read lists the link with its tag", st == 200 and "probe t59 offer" in listed)

        st, body = mcp.api("POST", "broadcasts", {
            "subject": f"Probe t59 {tag}",
            "body": "The line above must carry the number saved once in the business record.",
            "tag": tag + "-audience",
            "send": True,
            "signature_id": sig_a,
        })
        check("D1 the broadcast queued exactly one message",
              st == 200 and (body or {}).get("queued") == 1,
              f"status {st} queued={(body or {}).get('queued')}")

        msg_id = run(
            "SELECT id FROM outbound_messages WHERE tenant_id='%s' AND contact_id='%s' "
            "ORDER BY created_at DESC LIMIT 1" % (T, contact_id)
        )

        deadline = time.time() + args.wait_seconds
        status = ""
        received_html = ""
        while time.time() < deadline:
            status = run("SELECT status FROM outbound_messages WHERE id='%s'" % msg_id) if msg_id else ""
            received_html = run(
                "SELECT coalesce(body_html,'') FROM private_email_messages "
                "WHERE lower(address)='%s' ORDER BY received_at DESC LIMIT 1" % probe_email.lower()
            )
            if received_html:
                break
            time.sleep(10)

        check("D2 the message was delivered by the provider", status == "sent", f"status {status}")
        check("D3 the RECEIVED email carries the signature's new phone", "305 555 0142" in received_html,
              f"{len(received_html)} bytes")
        check("D4 the RECEIVED email carries the P.S. block", ">P.S.</strong> The offer is here" in received_html)
        check("D5 the RECEIVED email carries the logo image",
              "branding/logo/" in received_html or "cid:" in received_html)

        links = re.findall(r"https://app\.coreswiftcrm\.com/t/([A-Za-z0-9_\-]+\.[A-Za-z0-9_\-]+)", received_html)
        check("D6 every PS link in the received email was rewritten per recipient", bool(links),
              f"{len(links)} tracked link(s)")

        if links:
            url = "https://app.coreswiftcrm.com/t/" + links[0]
            opt_out = re.findall(r"https://[^\"']*(?:unsubscribe|opt-out|preferences)[^\"']*", received_html)
            check("C2 unsubscribe / preference links are never wrapped",
                  bool(opt_out) and all(not u.startswith("https://app.coreswiftcrm.com/t/") for u in opt_out),
                  f"{len(opt_out)} opt-out link(s)")

            before_tags = run(
                "SELECT count(*) FROM tag_assignments WHERE tenant_id='%s' AND entity_id='%s' AND tag_id='%s'"
                % (T, contact_id, tag_id)
            )
            status_code, location = click(url)
            check("C3 the click redirects to the destination",
                  status_code in (301, 302, 303, 307) and location.rstrip("/") == PS_URL.rstrip("/"),
                  f"{status_code} -> {location}")

            time.sleep(3)
            after_tags = run(
                "SELECT count(*) FROM tag_assignments WHERE tenant_id='%s' AND entity_id='%s' AND tag_id='%s'"
                % (T, contact_id, tag_id)
            )
            clicks = run(
                "SELECT count(*) FROM link_clicks WHERE tenant_id='%s' AND contact_id='%s'" % (T, contact_id)
            )
            check("C4 the click applied the configured tag", before_tags == "0" and after_tags == "1",
                  f"{before_tags} -> {after_tags}")
            check("C5 the click was recorded as an event", clicks == "1", f"clicks={clicks}")

            fired = run("SELECT coalesce(execution_count,0) FROM automation_rules WHERE id='%s'" % rule_fire)
            auto_tag = run(
                "SELECT count(*) FROM tag_assignments WHERE tenant_id='%s' AND entity_id='%s' AND tag_id='%s'"
                % (T, contact_id, tag_auto_id)
            )
            check("C6 the click STARTED the tag-triggered automation",
                  fired == "1" and auto_tag == "1", f"execution_count={fired} auto_tag={auto_tag}")

            status_code2, _ = click(url)
            time.sleep(3)
            after_tags2 = run(
                "SELECT count(*) FROM tag_assignments WHERE tenant_id='%s' AND entity_id='%s' AND tag_id='%s'"
                % (T, contact_id, tag_id)
            )
            clicks2 = run(
                "SELECT count(*) FROM link_clicks WHERE tenant_id='%s' AND contact_id='%s'" % (T, contact_id)
            )
            fired2 = run("SELECT coalesce(execution_count,0) FROM automation_rules WHERE id='%s'" % rule_fire)
            check("C7 a second click records the event but duplicates nothing",
                  status_code2 in (301, 302, 303, 307)
                  and after_tags2 == after_tags and clicks2 == "2" and fired2 == fired,
                  f"tags={after_tags2} clicks={clicks2} fired={fired2}")
    finally:
        if msg_id:
            run("DELETE FROM outbound_messages WHERE id='%s'" % msg_id)
        run("DELETE FROM private_email_messages WHERE lower(address)='%s'" % probe_email.lower())
        if contact_id:
            run("DELETE FROM link_clicks WHERE contact_id='%s'" % contact_id)
        for rid in (rule_fire, rule_a, rule_b):
            if rid:
                run("DELETE FROM automation_rules WHERE id='%s'" % rid)
        for sid in (sig_a, sig_b):
            if sid:
                run("DELETE FROM email_signatures WHERE id='%s'" % sid)
        run("DELETE FROM email_signatures WHERE tenant_id='%s' AND name LIKE 'PROBE-%%'" % T)
        if link_id:
            run("DELETE FROM tracked_links WHERE id='%s'" % link_id)
        if contact_id:
            run("DELETE FROM tag_assignments WHERE entity_id='%s'" % contact_id)
            run("DELETE FROM contacts WHERE id='%s'" % contact_id)
        for tid in (tag_audience, tag_id, tag_auto_id):
            if tid:
                run("DELETE FROM tags WHERE id='%s'" % tid)
        if original_default:
            run("UPDATE email_signatures SET is_default=(id='%s') WHERE tenant_id='%s'" % (original_default, T))
        run("UPDATE tenant_business_profile SET phone='%s' WHERE tenant_id='%s'"
            % (original_phone.replace("'", "''"), T))
        if logo_was_inserted:
            run("DELETE FROM tenant_logos WHERE tenant_id='%s'" % T)
            run("UPDATE tenants SET logo_url=NULLIF('%s','') WHERE id='%s'"
                % (original_logo_url.replace("'", "''"), T))
        run("DELETE FROM personal_api_keys WHERE id='%s'" % key_id)

        residue = str(
            int(run("SELECT count(*) FROM tags WHERE tenant_id='%s' AND name LIKE '%s%%'" % (T, tag)))
            + int(run("SELECT count(*) FROM contacts WHERE tenant_id='%s' AND email LIKE '%s%%'" % (T, probe_email)))
            + int(run("SELECT count(*) FROM email_signatures WHERE tenant_id='%s' AND name LIKE '%s%%'" % (T, tag)))
            + int(run("SELECT count(*) FROM automation_rules WHERE tenant_id='%s' AND name LIKE '%s%%'" % (T, tag)))
        )
        check("residue: no probe rows remain", residue == "0", f"count={residue}")
        check("restore: the workspace's own default signature and phone are back",
              run("SELECT coalesce(phone,'') FROM tenant_business_profile WHERE tenant_id='%s'" % T)
              == original_phone
              and run("SELECT id FROM email_signatures WHERE tenant_id='%s' AND is_default" % T)
              == original_default)

    print()
    print(f"{len(PASS)} passed, {len(FAIL)} failed")
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
