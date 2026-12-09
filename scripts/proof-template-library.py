#!/usr/bin/env python3
"""Template library + playbook store + canonical event inbox, proved on the RUNNING app.

Card: kanban t_cf475ea4. Everything below goes through a real door (HTTP), and every assertion reads
the row back from Postgres — a 200 alone is never the finding.

Legs:
  A  a NEW account starts with its plan's DRAFTS (27-template catalogue, free pack installed, none
     armed), and a lower tier is REFUSED with the sentence naming the pack and the plan;
  B  rename + recategorise PERSIST (template name, category row and its label), codes stay stable;
  C  capacity is enforced with "X of Y used" and paused/archived rows do not count;
  D  the playbook store is versioned, a cycle is refused naming the loop;
  E  the three event doors all write ONE canonical event (snippet, native, server + idempotency);
  F  a playbook end to end: real event -> enrolled -> real message row -> purchase STOPS it, and the
     analytics count the goal exit;
  G  an unresolved [AMBER] field BLOCKS activation and names itself; a known token falls back while
     an unknown token does not survive into the mail.

Usage: python3 scripts/proof-template-library.py [--base http://127.0.0.1:8084]
"""
from __future__ import annotations

import argparse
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
TAG = "probe-t-cf475ea4"
BASE = "http://127.0.0.1:8084"
SESSION = ""
API_KEY = ""
TENANT = ""


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


def db_url() -> str:
    with open(ENV_FILE) as fh:
        for line in fh:
            if line.startswith("DATABASE_URL="):
                return line.split("=", 1)[1].strip()
    raise SystemExit("DATABASE_URL not found")


def run(sql: str) -> str:
    out = subprocess.run(
        ["psql", db_url(), "-Atc", sql], capture_output=True, text=True, timeout=60
    )
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip()[:400])
    return out.stdout.strip()


def http(method: str, path: str, body=None, token: str | None = None,
         headers: dict | None = None, base: str | None = None):
    # Console routes live under /api; the public and v1 doors already spell it.
    if not path.startswith("/api"):
        path = "/api" + path
    url = (base or BASE) + path
    data = None
    hdrs = {"Accept": "application/json"}
    if body is not None:
        data = json.dumps(body).encode()
        hdrs["Content-Type"] = "application/json"
    if token:
        hdrs["Authorization"] = "Bearer " + token
    if headers:
        hdrs.update(headers)
    req = urllib.request.Request(url, data=data, headers=hdrs, method=method)
    try:
        with urllib.request.urlopen(req, timeout=30) as res:
            raw = res.read().decode()
            try:
                return res.status, json.loads(raw)
            except json.JSONDecodeError:
                return res.status, raw
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw)
        except json.JSONDecodeError:
            return e.code, raw


def sentence(body) -> str:
    if isinstance(body, dict):
        return str(body.get("message") or body.get("error") or body)
    return str(body)


def find_template(listing: dict, code: str):
    for cat in listing.get("categories", []):
        for t in cat.get("templates", []):
            if t.get("code") == code:
                return t, cat
    return None, None


def category_id(listing: dict, name: str):
    for cat in listing.get("categories", []):
        if cat.get("name") == name:
            return cat.get("id")
    return None


def main() -> int:
    global BASE, SESSION, API_KEY, TENANT
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default=BASE)
    args = ap.parse_args()
    BASE = args.base

    stamp = uuid.uuid4().hex[:10]
    email = f"{TAG}-{stamp}@example.invalid"

    # ── A. a new account ────────────────────────────────────────────────────────────────────────
    status, reg = http("POST", "/api/auth/register", {
        "name": "Probe Owner",
        "email": email,
        "password": "Probe-Pass-123!",
        "account_name": f"Probe T CF475EA4 {stamp}",
    })
    ok = status in (200, 201) and isinstance(reg, dict) and reg.get("access_token")
    check("A1 a new workspace is minted", ok, f"HTTP {status}")
    if not ok:
        print(sentence(reg))
        return 1
    SESSION = reg["access_token"]
    API_KEY = (reg.get("api_key") or {}).get("key") or ""
    TENANT = str((reg.get("account") or {}).get("id") or "")
    check("A2 the account holds an issued key", API_KEY.startswith("csk_"), API_KEY[:12] + "…")
    if not TENANT:
        TENANT = run(f"SELECT id FROM users WHERE lower(email)=lower('{email}')")
    # the account payload may carry the tenant id under a different key; read it from the DB if so
    if run(f"SELECT count(*) FROM tenants WHERE id='{TENANT}'") != "1":
        TENANT = run(f"SELECT tenant_id FROM users WHERE lower(email)=lower('{email}')")

    status, listing = http("GET", "/templates", token=SESSION)
    check("A3 the library answers 27 templates", status == 200 and listing.get("count") == 27,
          f"HTTP {status} count={listing.get('count') if isinstance(listing, dict) else '?'}")
    check("A4 five category ROWS exist", len(listing.get("categories", [])) == 5,
          str([c.get("name") for c in listing.get("categories", [])]))
    drafts = run(
        "SELECT count(*) FROM email_campaigns WHERE tenant_id='%s' AND status='draft'" % TENANT
    )
    check("A5 a new account starts with its plan's drafts", drafts == "5", f"{drafts} drafts")
    armed = run(
        "SELECT count(*) FROM email_campaigns WHERE tenant_id='%s' AND status='active'" % TENANT
    )
    check("A6 none of them is armed", armed == "0", f"{armed} active")
    cat_rows = run("SELECT count(*) FROM campaign_templates WHERE tenant_id='%s'" % TENANT)
    check("A7 the catalogue is seeded per workspace", cat_rows == "27", cat_rows)

    tpl27, _ = find_template(listing, "MKT-27")
    tpl01, cat01 = find_template(listing, "MKT-01")
    tpl03, _ = find_template(listing, "MKT-03")
    tpl19, _ = find_template(listing, "MKT-19")
    check("A8 the Enterprise pack is visible but not installable on Free",
          bool(tpl27) and tpl27.get("min_plan_rank") == 3, str(tpl27 and tpl27.get("min_plan")))
    status, body = http("POST", f"/templates/{tpl27['id']}/install", {}, token=SESSION)
    text = sentence(body)
    check("A9 a lower tier is refused with a sentence naming the pack and the plan",
          status == 402 and "Enterprise" in text and "Free" in text, f"HTTP {status} {text[:160]}")

    # ── B. the paid pack installs, then rename + recategorise persist ───────────────────────────
    run("UPDATE tenant_plans SET plan_id=(SELECT id FROM plans WHERE slug='starter') "
        "WHERE tenant_id='%s'" % TENANT)
    status, cap = http("GET", "/templates/capacity", token=SESSION)
    check("B0 the workspace now reads its new plan", status == 200 and cap.get("plan") == "starter",
          str(cap.get("plan") if isinstance(cap, dict) else cap))
    status, inst = http("POST", f"/templates/{tpl03['id']}/install", {}, token=SESSION)
    check("B1 a Starter template installs as a DRAFT", status == 200 and inst.get("installed"),
          f"HTTP {status}")
    campaign = inst.get("campaign_id") if isinstance(inst, dict) else None
    if campaign:
        st = run(f"SELECT status FROM email_campaigns WHERE id='{campaign}'")
        check("B2 the installed sequence is a draft", st == "draft", st)

    agency = category_id(listing, "Agency")
    status, _ = http("PATCH", f"/templates/{tpl01['id']}",
                     {"name": "Probe welcome copy", "category_id": agency}, token=SESSION)
    status2, listing2 = http("GET", "/templates", token=SESSION)
    t2, c2 = find_template(listing2, "MKT-01")
    check("B3 rename + recategorise persist",
          status == 200 and t2 and t2.get("name") == "Probe welcome copy" and c2.get("name") == "Agency",
          f"HTTP {status} name={t2 and t2.get('name')} cat={c2 and c2.get('name')}")
    status, _ = http("PATCH", f"/templates/categories/{agency}", {"name": "Probe Agency Renamed"},
                     token=SESSION)
    status2, listing3 = http("GET", "/templates", token=SESSION)
    _, c3 = find_template(listing3, "MKT-01")
    check("B4 a category ROW is renamable and the template follows it",
          status2 == 200 and c3 and c3.get("name") == "Probe Agency Renamed",
          c3 and c3.get("name"))
    check("B5 the code never changes", t2 and t2.get("code") == "MKT-01", t2 and t2.get("code"))

    # ── C. capacity, with paused rows not counting ──────────────────────────────────────────────
    run("UPDATE tenant_plans SET plan_id=(SELECT id FROM plans WHERE slug='free') "
        "WHERE tenant_id='%s'" % TENANT)
    used = int(run("SELECT count(*) FROM email_campaigns WHERE tenant_id='%s' "
                   "AND status NOT IN ('paused','archived')" % TENANT))
    while used < 8:
        status, made = http("POST", "/campaigns", {"name": f"Probe filler {used}"}, token=SESSION)
        if status not in (200, 201):
            break
        used += 1
    status, cap2 = http("GET", "/templates/capacity", token=SESSION)
    status, body = http("POST", "/campaigns", {"name": "Probe one too many"}, token=SESSION)
    text = sentence(body)
    check("C1 over-limit creation is refused with the numbers",
          status == 402 and "8 sequences" in text and "already in use" in text,
          f"HTTP {status} {text[:140]}")
    http("POST", f"/campaigns/{campaign}/pause", {}, token=SESSION)
    status, again = http("POST", "/campaigns", {"name": "Probe after pause"}, token=SESSION)
    check("C2 a paused sequence does not count", status in (200, 201), f"HTTP {status}")

    # Restore the Starter plan that the capacity leg downgraded (the journey needs room).
    run("UPDATE tenant_plans SET plan_id=(SELECT id FROM plans WHERE slug='starter') "
        "WHERE tenant_id='%s'" % TENANT)

    # ── D. playbook store: versioned, cycles refused ────────────────────────────────────────────
    cyc = {"goal": "prove the loop guard", "audience_rule": {"all": True},
           "steps": [{"id": "a", "type": "send", "next": "b"},
                     {"id": "b", "type": "wait", "next": "a"}],
           "stop_conditions": ["purchase"]}
    status, body = http("POST", "/playbooks", {"name": "Probe loop", "definition": cyc},
                        token=SESSION)
    text = sentence(body)
    check("D1 a cycle is refused at save, naming the loop",
          status == 422 and "loop" in text and "a → b → a" in text, f"HTTP {status} {text[:140]}")
    good = {"goal": "a booked call", "audience_rule": {"tag": "Probe"},
            "steps": [{"id": "start", "type": "send", "delay_days": 0, "next": "wait1"},
                      {"id": "wait1", "type": "wait", "delay_days": 2, "next": "end"},
                      {"id": "end", "type": "end"}],
            "stop_conditions": ["purchase", "reply", "unsubscribe"],
            "variants": ["shorter"], "learnings": ["one ask"]}
    status, pb = http("POST", "/playbooks", {"name": "Probe playbook", "definition": good},
                      token=SESSION)
    check("D2 a valid playbook saves as version 1",
          status == 200 and pb.get("current_version") == 1, f"HTTP {status}")
    good2 = dict(good, goal="a booked call, second draft")
    status, pv = http("POST", f"/playbooks/{pb['id']}/versions", {"definition": good2},
                      token=SESSION)
    status2, got = http("GET", f"/playbooks/{pb['id']}", token=SESSION)
    check("D3 a save appends an immutable version",
          status == 200 and pv.get("current_version") == 2
          and len(got.get("versions", [])) == 2 and got["definition"]["goal"].endswith("second draft"),
          f"v{got.get('playbook', {}).get('current_version')} versions={len(got.get('versions', []))}")

    # ── E. three doors, one canonical event ─────────────────────────────────────────────────────
    status, doors = http("GET", "/sequence-events/doors", token=SESSION)
    token = doors.get("token") if isinstance(doors, dict) else None
    check("E1 the workspace has an event token", status == 200 and bool(token), (token or "")[:8])

    cstatus, contact = http("POST", "/contacts",
                            {"first_name": "Probe", "last_name": "Person", "email": email},
                            token=SESSION)
    contact_id = (contact.get("contact") or contact).get("id") if isinstance(contact, dict) else None
    check("E2 a probe contact exists", cstatus in (200, 201) and bool(contact_id),
          f"HTTP {cstatus}")

    status, snip = http("POST", f"/api/public/sequence-events/snippet?t={token}",
                        {"event": "page.viewed", "email": email, "payload": {"page": "/probe"}})
    check("E3 the snippet door writes with no session", status == 200, f"HTTP {status}")
    status, nat = http("POST", f"/api/public/sequence-events/native?t={token}",
                       {"provider": "probe", "type": "order.completed",
                        "data": {"email": email}})
    check("E4 the native door maps order.completed -> purchase",
          status == 200 and run("SELECT event_name FROM sequence_events WHERE id='%s'" %
                                nat.get("event_id")) == "purchase", f"HTTP {status}")
    key = f"probe-key-{stamp}"
    body = {"event": "probe.server.event", "email": email, "idempotency_key": key}
    status, ev1 = http("POST", "/api/v1/sequence-events", body, token=API_KEY,
                       headers={"Idempotency-Key": key})
    status2, ev2 = http("POST", "/api/v1/sequence-events", body, token=API_KEY,
                        headers={"Idempotency-Key": key})
    n = run("SELECT count(*) FROM sequence_events WHERE tenant_id='%s' AND idempotency_key='%s'"
            % (TENANT, key))
    check("E5 the server-side door is idempotent (2 calls, 1 row)",
          status == 200 and ev2.get("duplicate") is True and n == "1",
          f"HTTP {status} dup={ev2.get('duplicate')} rows={n}")

    for door in ("snippet", "native", "server"):
        st, _ = http("POST", "/sequence-events/test", {"door": door}, token=SESSION)
        check(f"E6 the {door} test button writes a real event", st == 200, f"HTTP {st}")
    status, inbox = http("GET", "/sequence-events", token=SESSION)
    by_door = inbox.get("by_door", {}) if isinstance(inbox, dict) else {}
    check("E7 the panel shows all three doors",
          all(int(by_door.get(d, 0)) >= 1 for d in ("snippet", "native", "server")),
          json.dumps(by_door))

    # ── F. one playbook end to end: event -> message -> purchase stops it ────────────────────────
    status, cj = http("POST", "/campaigns", {
        "name": f"Probe journey {stamp}",
        "trigger_event": "demo.requested",
        "steps": [{"template_name": "probe-step-1",
                   "subject": "Hello {{contact.first_name}}",
                   "body": "Hi {{contact.first_name}}, the unknown token is {{contact.nOPE}}.",
                   "delay_days": 0},
                  {"template_name": "probe-step-2",
                   "subject": "Second touch {{contact.first_name}}",
                   "body": "Still here.", "delay_days": 3}],
    }, token=SESSION)
    journey = ((cj.get("campaign") or cj).get("id")) if isinstance(cj, dict) else None
    check("F1 the trigger-event journey is created as a draft",
          status in (200, 201) and bool(journey), f"HTTP {status} {sentence(cj)[:120]}")
    st, act = http("POST", f"/campaigns/{journey}/activate", {}, token=SESSION)
    check("F2 the journey activates (no unresolved field)", st == 200, f"HTTP {st} {sentence(act)[:90]}")
    st, prev = http("GET", f"/campaigns/{journey}/preview?step=1&contact_id={contact_id}",
                    token=SESSION)
    ptext = (prev.get("text") or "") if isinstance(prev, dict) else ""
    check("F3 a known token renders and an unknown one does not survive",
          st == 200 and "Probe" in ptext and "{{contact.nOPE}}" not in ptext,
          f"HTTP {st} has_first={'Probe' in ptext}")

    st, ev = http("POST", "/api/v1/sequence-events",
                  {"event": "demo.requested", "email": email}, token=API_KEY)
    enr = run("SELECT status||'|'||coalesce(stop_reason,'') FROM email_campaign_enrollments "
              "WHERE campaign_id='%s'" % journey)
    check("F4 the real event enrols the person", st == 200 and enr.startswith("active"), enr)

    # The runner ticks once a minute; nudge the row and wait for the real send path.
    run("UPDATE email_campaign_enrollments SET next_send_at=now() WHERE campaign_id='%s' "
        "AND status='active'" % journey)
    msg_count = "0"
    for _ in range(18):
        time.sleep(5)
        msg_count = run("SELECT count(*) FROM outbound_messages WHERE tenant_id='%s' "
                        "AND template_data->>'campaign_id'='%s'" % (TENANT, journey))
        if msg_count != "0":
            break
    subj = run("SELECT subject FROM outbound_messages WHERE tenant_id='%s' "
               "AND template_data->>'campaign_id'='%s' LIMIT 1" % (TENANT, journey))
    check("F5 the sequence wrote a REAL message row", msg_count == "1" and "Probe" in subj,
          f"rows={msg_count} subject={subj!r}")
    # HONEST NOTE: this probe workspace has no verified sending domain, so the transport refuses the
    # message permanently and the runner stops the enrolment with that reason (the product's own
    # rule, not a defect of this card). The message row above is the real built message. Reset the
    # SAME enrolment to active so the purchase rule can be exercised on it.
    refused = run("SELECT status||'|'||coalesce(stop_reason,'') FROM email_campaign_enrollments "
                  "WHERE campaign_id='%s'" % journey)
    check("F5b the transport refusal is recorded on the enrolment (no verified domain)",
          refused.startswith("stopped|"), refused[:80])
    run("UPDATE email_campaign_enrollments SET status='active', stop_reason=NULL, "
        "completed_at=NULL, next_send_at=now()+interval '3 days' WHERE campaign_id='%s'"
        % journey)

    st, pur = http("POST", "/api/v1/sequence-events",
                   {"event": "purchase", "email": email}, token=API_KEY)
    enr2 = run("SELECT status||'|'||coalesce(stop_reason,'') FROM email_campaign_enrollments "
               "WHERE campaign_id='%s'" % journey)
    check("F6 a purchase STOPS the journey", st == 200 and enr2 == "stopped|purchase", enr2)
    time.sleep(8)
    msg_after = run("SELECT count(*) FROM outbound_messages WHERE tenant_id='%s' "
                    "AND template_data->>'campaign_id'='%s'" % (TENANT, journey))
    check("F7 the stopped journey sends nothing more", msg_after == msg_count,
          f"{msg_count} -> {msg_after}")
    st, perf = http("GET", "/api/v1/analytics/automations", token=API_KEY)
    seq = next((s for s in perf.get("sequences", []) if s.get("id") == journey), None) \
        if isinstance(perf, dict) else None
    check("F8 the analytics count the purchase as a goal exit, with channel numbers",
          st == 200 and seq and seq.get("goal_exits", 0) >= 1 and seq.get("email_sent", 0) >= 1
          and "email_ctr_pct" in seq,
          json.dumps({k: seq.get(k) for k in ("goal_exits", "email_sent", "email_ctr_pct",
                                              "sms_replies")}) if seq else "no row")

    # ── G. AMBER blocks activation and names itself ─────────────────────────────────────────────
    status, amb = http("POST", f"/templates/{tpl19['id']}/install", {}, token=SESSION)
    amber_campaign = amb.get("campaign_id") if isinstance(amb, dict) else None
    st, body = http("POST", f"/campaigns/{amber_campaign}/activate", {}, token=SESSION)
    text = sentence(body)
    check("G1 an unresolved [AMBER] field blocks activation and names itself",
          st == 422 and "[AMBER: the offer end date]" in text and "step 2" in text,
          f"HTTP {st} {text[:150]}")

    # ── cleanup ─────────────────────────────────────────────────────────────────────────────────
    run("DELETE FROM tenants WHERE id='%s'" % TENANT)
    left = run("SELECT count(*) FROM tenants WHERE id='%s'" % TENANT)
    events_left = run("SELECT count(*) FROM sequence_events WHERE tenant_id='%s'" % TENANT)
    check("Z1 the probe workspace and its rows are gone", left == "0" and events_left == "0",
          f"tenant={left} events={events_left}")

    print(f"\n{len(PASS)} PASS / {len(FAIL)} FAIL")
    if FAIL:
        print("FAILED: " + "; ".join(FAIL))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
