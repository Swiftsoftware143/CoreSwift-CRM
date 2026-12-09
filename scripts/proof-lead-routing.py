#!/usr/bin/env python3
"""Prove the lead-routing contract end to end on the LIVE binary (kanban t_63ea8a37).

One script, two scopes, because the contract has two halves:

  * `client` — a lead pushed on a CLIENT's behalf lands in THAT client's workspace with the same
    source tag and a Prospect tag, on that workspace's `All Prospects` list, and is NOT in the
    operator's workspace. (The portfolio rule: written into the tenant the key resolves.)
  * `owner` — the full lifecycle in the operator's own workspace: a Facebook lead arrives on
    `All Prospects`; a purchase applies `<Product> Customer` and removes `<Product> Prospect` in the
    SAME write, moving that product's master list count by its rule; tag `Churned` is refused as a
    second spelling and lands on `Dead`, which puts the card on the `Dead` list.

Everything it creates is deleted, and the list counts are compared back to the baseline.

    SCOPE=client MCP_KEY_FILE=... API_KEY_FILE=... OTHER_KEY_FILE=... \
      DATABASE_URL=... python3 scripts/proof-lead-routing.py

`MCP_KEY_FILE` is the workspace key the reads go through (MCP door); `API_KEY_FILE` the same
workspace's key for the two plain HTTP doors; `OTHER_KEY_FILE` the OTHER workspace's key, used only
for the "it is not there" cross-check. `TENANT_ID` names the workspace the key belongs to.
"""
import json
import os
import subprocess
import sys
import urllib.error
import urllib.request
import uuid

SCOPE = os.environ.get("SCOPE", "owner")
DOOR = os.environ.get("DOOR", "http://127.0.0.1:8084/api/mcp")
API = os.environ.get("API", "http://127.0.0.1:8084")
MCP_KEY_FILE = os.environ.get("MCP_KEY_FILE", "/tmp/wp_key")
API_KEY_FILE = os.environ.get("API_KEY_FILE", MCP_KEY_FILE)
OTHER_KEY_FILE = os.environ.get("OTHER_KEY_FILE", "")
TENANT_ID = os.environ.get("TENANT_ID", "6da740f8-5083-4619-926a-bbd59f4fba92")
PRODUCT = os.environ.get("PRODUCT", "FunnelSwift")
TAG = uuid.uuid4().hex[:8]
EMAIL = f"dana.leadbank{TAG}@leadbank.test"  # reserved TLD: no real delivery can ever happen
# A second identity for the MCP door. On this domain every address is a HARNESS address
# (probe_addr lists the bare `test` TLD), so the SPOKE door deliberately stamps the column 'probe'
# while still tagging the channel — probe traffic stays countable. The console/MCP door writes no
# such label, so IT is where the column fill is proved; both contacts carry the channel tag.
EMAIL_MCP = f"dana.leadbankmcp{TAG}@leadbank.test"
EMAILS = [EMAIL, EMAIL_MCP]

results = []


def ok(name, detail=""):
    results.append((True, name, detail))
    print(f"  PASS  {name}" + (f" — {detail}" if detail else ""))


def bad(name, detail=""):
    results.append((False, name, detail))
    print(f"  FAIL  {name}" + (f" — {detail}" if detail else ""))


def read_key(path):
    with open(path) as fh:
        return fh.read().strip()


def mcp(tool, args, key_file=None):
    payload = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": tool, "arguments": args}}
    req = urllib.request.Request(
        DOOR,
        data=json.dumps(payload).encode(),
        method="POST",
        headers={"Content-Type": "application/json",
                 "Accept": "application/json, text/event-stream",
                 "Authorization": "Bearer " + read_key(key_file or MCP_KEY_FILE)},
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        envelope = json.loads(resp.read().decode())
    result = envelope.get("result", {})
    text = (result.get("content") or [{}])[0].get("text", "")
    if result.get("isError"):
        raise RuntimeError(f"{tool}: {text[:300]}")
    return json.loads(text) if text.strip().startswith(("{", "[")) else text


def api(method, path, body=None, key_file=None):
    """Call the console API through the MCP door's generic tool (the same handlers)."""
    args = {"method": method, "path": path}
    if body is not None:
        args["body"] = body
    answered = mcp("coreswift_api", args, key_file)
    if isinstance(answered, dict) and "status" in answered and "body" in answered:
        return answered["status"], answered["body"]
    return 200, answered


def http(method, path, body, key_file=None):
    req = urllib.request.Request(
        API + path,
        data=json.dumps(body).encode() if body is not None else None,
        method=method,
        headers={"Content-Type": "application/json",
                 "Authorization": "Bearer " + read_key(key_file or API_KEY_FILE)},
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            return resp.status, json.loads(resp.read().decode() or "{}")
    except urllib.error.HTTPError as err:
        raw = err.read().decode()
        try:
            return err.code, json.loads(raw)
        except Exception:
            return err.code, {"raw": raw[:300]}


def lists(key_file=None):
    body = mcp("coreswift_list_lists", {"limit": 200}, key_file)
    items = body.get("items", body if isinstance(body, list) else [])
    return {i["name"]: i for i in items}


def rows(body, *keys):
    if isinstance(body, list):
        return body
    if isinstance(body, dict):
        for k in keys:
            if isinstance(body.get(k), list):
                return body[k]
    return []


def members(list_id, key_file=None):
    body = mcp("coreswift_list_list_members", {"list_id": list_id, "limit": 200}, key_file)
    return {(i.get("email") or "").lower() for i in rows(body, "items")}


def tag_names(contact_id, key_file=None):
    _, body = api("GET", f"tags/entity/contact/{contact_id}", key_file=key_file)
    return {t.get("name") for t in rows(body, "tags") if isinstance(t, dict)}


def find_contact(email=None, key_file=None):
    _, body = api("GET", f"contacts/search?q={email or EMAIL}", key_file=key_file)
    for row in rows(body, "contacts"):
        if (row.get("email") or "").lower() == (email or EMAIL):
            return row
    return None


def push_lead():
    return http(
        "POST",
        "/api/external/contacts",
        {"first_name": "Lead Routing", "last_name": f"Probe {TAG}", "email": EMAIL,
         "source": "Facebook", "source_app": "funnelswift"},
    )


def cleanup():
    for addr in EMAILS:
        subprocess.run(
            ["psql", os.environ["DATABASE_URL"], "-v", "ON_ERROR_STOP=1", "-Atc",
             f"DELETE FROM contacts WHERE email = '{addr}';"],
            check=True, capture_output=True,
        )
        subprocess.run(
            ["psql", os.environ["DATABASE_URL"], "-v", "ON_ERROR_STOP=1", "-Atc",
             f"DELETE FROM outbound_messages WHERE to_email = '{addr}';"],
            check=False, capture_output=True,
        )


def common_capture_checks():
    status, body = push_lead()
    if status in (200, 201):
        ok("Facebook lead accepted by POST /api/external/contacts", f"HTTP {status}")
    else:
        bad("Facebook lead accepted by POST /api/external/contacts", f"HTTP {status} {body}")
        return None

    found = find_contact()
    if not found:
        bad("the lead is readable in the workspace the key resolves")
        return None
    ok("the lead is readable in the workspace the key resolves", found["id"])

    if str(found.get("tenant_id")).lower() == TENANT_ID.lower():
        ok("the row's tenant_id is the workspace the key resolves", TENANT_ID)
    else:
        bad("the row's tenant_id is the workspace the key resolves", f"got {found.get('tenant_id')}")

    source = found.get("source")
    if source in ("Source: Facebook", "probe"):
        ok("spoke door stamps its own label on a harness address, and still tags the channel", source)
    else:
        bad("spoke door stamps its own label on a harness address, and still tags the channel",
            f"got {source!r}")

    tags = tag_names(found["id"])
    if "Source: Facebook" in tags:
        ok("the card carries the tag Source: Facebook", f"tags={sorted(x for x in tags if x)}")
    else:
        bad("the card carries the tag Source: Facebook", f"tags={sorted(x for x in tags if x)}")
    if "Prospect" in tags:
        ok("the captured lead carries tag Prospect")
    else:
        bad("the captured lead carries tag Prospect")

    # ── the MCP door: an agent pushes a lead with its channel, spelled loosely ────────────────
    created = mcp(
        "coreswift_create_contact",
        {"first_name": "Lead Routing", "last_name": f"MCP {TAG}", "email": EMAIL_MCP,
         "source": "FB page"},
    )
    if isinstance(created, dict) and created.get("status") in (200, 201):
        ok("coreswift_create_contact accepted `source`", f"HTTP {created.get('status')}")
    else:
        bad("coreswift_create_contact accepted `source`", str(created)[:200])

    via_mcp = find_contact(EMAIL_MCP)
    if not via_mcp:
        bad("the MCP-created lead is readable")
        return found["id"]
    mcp_tags = tag_names(via_mcp["id"])
    if via_mcp.get("source") == "Source: Facebook":
        ok("MCP door: contacts.source is the ONE spelling", via_mcp.get("source"))
    else:
        bad("MCP door: contacts.source is the ONE spelling", f"got {via_mcp.get('source')!r}")
    if "Source: Facebook" in mcp_tags and "Prospect" in mcp_tags:
        ok("MCP door: 'FB page' normalised to the Facebook tag, plus Prospect",
           f"tags={sorted(x for x in mcp_tags if x)}")
    else:
        bad("MCP door: 'FB page' normalised to the Facebook tag, plus Prospect",
            f"tags={sorted(x for x in mcp_tags if x)}")

    return found["id"]


def main():
    base = lists()
    if "All Prospects" not in base:
        bad("this workspace has the All Prospects list")
        return 2
    if SCOPE == "owner":
        for needed in ("Dead", f"{PRODUCT} Master list"):
            if needed not in base:
                bad(f"this workspace has the list: {needed}")
                return 2
    before = {n: base[n]["member_count"] for n in base}

    print(f"scope={SCOPE} workspace={TENANT_ID} baseline={ {n: v for n, v in before.items() if v} }")
    contact_id = common_capture_checks()
    if not contact_id:
        cleanup()
        return 2

    # the portfolio rule: nothing was copied into the OTHER workspace
    if OTHER_KEY_FILE and SCOPE == "client":
        leaked = [a for a in EMAILS if find_contact(a, OTHER_KEY_FILE)]
        if not leaked:
            ok("the leads are NOT in the other workspace (written into the client's own)")
        else:
            bad("the leads are NOT in the other workspace (written into the client's own)", ", ".join(leaked))

    # All Prospects membership + the count moving by the rule (two captured leads)
    ap = base["All Prospects"]["id"]
    ap_members = members(ap)
    if EMAIL in ap_members and EMAIL_MCP in ap_members:
        ok("both captured leads are on the All Prospects list")
    else:
        bad("both captured leads are on the All Prospects list",
            f"spoke={EMAIL in ap_members} mcp={EMAIL_MCP in ap_members}")
    after_capture = lists()
    if after_capture["All Prospects"]["member_count"] == before["All Prospects"] + 2:
        ok("All Prospects member_count moved by the rule",
           f"{before['All Prospects']} -> {after_capture['All Prospects']['member_count']}")
    else:
        bad("All Prospects member_count moved by the rule",
            f"{before['All Prospects']} -> {after_capture['All Prospects']['member_count']}")

    if SCOPE == "owner":
        # ── purchase flips prospect -> customer ─────────────────────────────────────────────
        mcp("coreswift_assign_tag", {"contact_id": contact_id, "name": f"{PRODUCT} Prospect"})
        if f"{PRODUCT} Prospect" in tag_names(contact_id):
            ok("prospect marker present before the purchase")
        else:
            bad("prospect marker present before the purchase")

        status, body = http(
            "POST",
            "/api/v1/webhooks/purchase",
            {"source_app": "funnelswift", "tenant_id": TENANT_ID, "product": PRODUCT,
             "purchase_id": f"lead-routing-probe-{TAG}",
             "buyer": {"email": EMAIL, "first_name": "Lead Routing", "last_name": f"Probe {TAG}"}},
        )
        if status in (200, 201):
            ok("purchase accepted by POST /api/v1/webhooks/purchase", f"HTTP {status}")
        else:
            bad("purchase accepted by POST /api/v1/webhooks/purchase", f"HTTP {status} {body}")

        bought = tag_names(contact_id)
        if f"{PRODUCT} Customer" in bought:
            ok("the buyer carries <Product> Customer")
        else:
            bad("the buyer carries <Product> Customer", f"tags={sorted(x for x in bought if x)}")
        if f"{PRODUCT} Prospect" not in bought:
            ok("the SAME write removed <Product> Prospect")
        else:
            bad("the SAME write removed <Product> Prospect", f"tags={sorted(x for x in bought if x)}")
        if "Prospect" not in bought:
            ok("the SAME write removed the general Prospect tag (the buyer left All Prospects)")
        else:
            bad("the SAME write removed the general Prospect tag (the buyer left All Prospects)",
                f"tags={sorted(x for x in bought if x)}")

        master = f"{PRODUCT} Master list"
        after_purchase = lists()
        moved = after_purchase[master]["member_count"] == before[master] + 1
        inside = EMAIL in members(after_purchase[master]["id"])
        if moved and inside:
            ok(f"{master} gained the buyer by rule", f"{before[master]} -> {after_purchase[master]['member_count']}")
        else:
            bad(f"{master} gained the buyer by rule",
                f"count {before[master]} -> {after_purchase[master]['member_count']}, member={inside}")

        # ── Churned is Dead, and the Dead list follows the tag ──────────────────────────────
        mcp("coreswift_assign_tag", {"contact_id": contact_id, "name": "Churned"})
        dead_tags = tag_names(contact_id)
        if "Dead" in dead_tags and "Churned" not in dead_tags:
            ok("tag 'Churned' applied as 'Dead' (alias, no third spelling)")
        else:
            bad("tag 'Churned' applied as 'Dead' (alias, no third spelling)",
                f"tags={sorted(x for x in dead_tags if x)}")

        after_dead = lists()
        inside_dead = EMAIL in members(after_dead["Dead"]["id"])
        moved_dead = after_dead["Dead"]["member_count"] == before["Dead"] + 1
        if inside_dead and moved_dead:
            ok("the Dead list gained the member by rule",
               f"{before['Dead']} -> {after_dead['Dead']['member_count']}")
        else:
            bad("the Dead list gained the member by rule",
                f"count {before['Dead']} -> {after_dead['Dead']['member_count']}, member={inside_dead}")

    # ── remove every probe row ─────────────────────────────────────────────────────────────
    cleanup()
    final = lists()
    checked = ["All Prospects"] + (["Dead"] if SCOPE == "owner" else [])
    drifted = [f"{n}: {before[n]}->{final[n]['member_count']}"
               for n in checked
               if n in final and n in before and final[n]["member_count"] != before[n]]
    if not drifted and find_contact() is None and find_contact(EMAIL_MCP) is None:
        ok("probe rows deleted; list counts back to baseline")
    else:
        bad("probe rows deleted; list counts back to baseline", "; ".join(drifted) or "a probe row survived")

    failed = [r for r in results if not r[0]]
    print(f"\n{len(results) - len(failed)}/{len(results)} checks passed")
    return 0 if not failed else 1


if __name__ == "__main__":
    sys.exit(main())
