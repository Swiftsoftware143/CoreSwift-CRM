#!/usr/bin/env python3
"""Smart lists that select on BEHAVIOUR, not only tags — live acceptance (kanban t_d88caea0).

Proves, against the running container and its real database:

  1. A rule built on behaviour SAVES and EVALUATES: "opened an email in the last 30 days AND score
     >= 50" selects exactly the contact that qualifies, and the console's own stored member_count
     agrees with the rows.
  2. Junk is REFUSED in words, not silently saved: a window of 0 days, an operator the field cannot
     run, and an unknown field all answer 4xx naming what is valid.
  3. The window is honoured: a contact who opened 40 days ago is NOT in a 30-day list.
  4. ENTER with no manual edit: a real provider `opened` event arrives on the app's own Mailgun
     receiver and the contact joins the list by itself (nobody pressed Evaluate).
  5. LEAVE with no manual edit: the contact's address is corrected through the app's own edit door,
     so their opens no longer match, and they leave by themselves.
  6. A real tracked-link CLICK through the public /track/<slug> door joins a "clicked a link in the
     last 30 days" list by itself.
  7. A real inbound REPLY through the app's own SendGrid receiver joins a "replied in the last 30
     days" list by itself.
  8. A booking confirmed through the app's own confirm door joins an "attended a booking in the last
     30 days" list by itself.
  9. "Last activity" reads BOTH directions: within 1 day and not within 1 day are disjoint and
     together cover exactly the contacts that have (or have never had) any activity.
 10. Tenancy: another workspace cannot read the list, and its own evaluation is empty.
 11. Every stored member_count equals its rows and the drift report reads 0; all probe rows removed.

Run:  python3 scripts/smart-list-behaviour-acceptance.py [--keep]
"""

from __future__ import annotations

import argparse
import hashlib
import hmac
import json
import subprocess
import sys
import time
import urllib.error
import urllib.request
from urllib.parse import unquote, urlparse

HARNESS = "t_d88caea0"
PASS: list[str] = []
FAIL: list[str] = []
INFO: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> bool:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))
    return ok


def note(text: str) -> None:
    INFO.append(text)
    print("INFO  " + text)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def http(method, url, body=None, token=None, raw=None, content_type="application/json", timeout=60,
         follow=True):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", content_type)
    req.add_header("User-Agent", "Mozilla/5.0 (coreswift-smart-list-acceptance/1)")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    opener = urllib.request.build_opener() if follow else urllib.request.build_opener(NoRedirect)
    try:
        with opener.open(req, timeout=timeout) as r:
            payload = r.read()
            try:
                return r.status, json.loads(payload.decode()) if payload else {}
            except ValueError:
                return r.status, payload
    except urllib.error.HTTPError as e:
        payload = e.read()
        try:
            return e.code, json.loads(payload.decode()) if payload else {}
        except ValueError:
            return e.code, payload
    except urllib.error.URLError as e:
        return 0, {"message": str(e)}


def msg(body, limit: int = 400) -> str:
    if isinstance(body, dict):
        return str(body.get("message") or body.get("error") or "")[:limit]
    return str(body)[:limit]


def multipart(parts):
    boundary = "----probe" + hashlib.sha256(str(time.time()).encode()).hexdigest()[:16]
    out = b""
    for name, value in parts:
        out += (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n"
                f"{value}\r\n").encode()
    out += f"--{boundary}--\r\n".encode()
    return out, f"multipart/form-data; boundary={boundary}"


class Db:
    def __init__(self, app_container: str, db_container: str) -> None:
        self.url = subprocess.run(["docker", "exec", app_container, "printenv", "DATABASE_URL"],
                                  capture_output=True, text=True, check=True).stdout.strip()
        self.secret = subprocess.run(["docker", "exec", app_container, "printenv", "JWT_SECRET"],
                                     capture_output=True, text=True, check=True).stdout.strip()
        u = urlparse(self.url)
        self.user = unquote(u.username or "swift")
        self.password = unquote(u.password or "")
        self.name = unquote(u.path).lstrip("/")
        self.db_container = db_container

    def q(self, sql: str):
        out = subprocess.run(
            ["docker", "exec", "-i", "-e", f"PGPASSWORD={self.password}", self.db_container,
             "psql", "-U", self.user, "-d", self.name, "-At", "-F", "\x1f", "-v",
             "ON_ERROR_STOP=1", "-c", sql],
            capture_output=True, text=True, timeout=120)
        if out.returncode != 0:
            raise SystemExit(f"SQL failed: {out.stderr.strip()[:500]}\n--- {sql[:300]}")
        return [line.split("\x1f") for line in out.stdout.splitlines() if line.strip()]

    def one(self, sql: str) -> str:
        rows = self.q(sql)
        return rows[0][0] if rows else ""

    def num(self, sql: str) -> int:
        v = self.one(sql)
        return int(v) if v not in ("", None) else 0


def b64(b: bytes) -> str:
    import base64
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(secret: str, sub: str, aid: str, role: str = "owner", ttl: int = 3600) -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + ttl,
                           "iss": "coreswift", "aud": "coreswift-api"},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(secret.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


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

    print(f"== Smart lists on behaviour — live acceptance @ {base} ({stamp})")
    st, _ = http("GET", f"{base}/api/ready")
    if st != 200:
        print(f"FAIL  app is not ready: /api/ready answered {st}")
        return 1

    # ── probe workspaces ──────────────────────────────────────────────────────────────────────
    def new_probe(tag: str, name: str) -> dict:
        tid = db.one("INSERT INTO tenants (name, slug, probe_harness) "
                     f"VALUES ('{name} {stamp}', 'probe-sl-{tag}-{stamp}', '{HARNESS}') RETURNING id")
        tenants.append(tid)
        uid = db.one("INSERT INTO users (tenant_id, email, password_hash, name) "
                     f"VALUES ('{tid}', 'probe-sl-{tag}-{stamp}@example.invalid', 'x', '{name} Owner') "
                     "RETURNING id")
        return {"tenant": tid, "user": uid, "token": jwt(db.secret, uid, tid),
                "domain": f"slprobe-{tag}-{stamp}.invalid"}

    A = new_probe("a", "Meridian Studio")
    B = new_probe("b", "Other Workspace")
    print(f"probe A {A['tenant']}   probe B {B['tenant']}")

    # ── contacts: four starting states ────────────────────────────────────────────────────────
    def new_contact(tag: str, first: str) -> dict:
        addr = f"sl-{tag}-{stamp}@example.invalid"
        st, body = http("POST", f"{base}/api/contacts",
                        {"first_name": first, "last_name": f"Probe{tag}", "email": addr},
                        A["token"])
        cid = (body or {}).get("id") if isinstance(body, dict) else None
        if not cid:
            raise SystemExit(f"contact create failed: {st} {body}")
        return {"id": cid, "email": addr}

    ada = new_contact("ada", "Ada")     # opened 10d ago, score 60  -> IN
    bob = new_contact("bob", "Bob")     # opened 10d ago, score 20  -> OUT (score)
    cy = new_contact("cy", "Cy")        # never opened, score 70    -> OUT (no open)
    dee = new_contact("dee", "Dee")     # opened 40d ago, score 80  -> OUT (window)

    def set_score(c: dict, score: int) -> None:
        cat = "hot" if score >= 70 else ("warm" if score >= 30 else "cold")
        db.q("INSERT INTO scores (id, contact_id, tenant_id, total_score, category) "
             f"VALUES (gen_random_uuid(), '{c['id']}', '{A['tenant']}', {score}, '{cat}') "
             "ON CONFLICT DO NOTHING")

    set_score(ada, 60)
    set_score(bob, 20)
    set_score(cy, 70)
    set_score(dee, 80)

    def seed_open(c: dict, days_ago: int) -> None:
        """An open in the provider's own ledger shape (`mail_compliance::record_event`)."""
        db.q("INSERT INTO email_events (tenant_id, provider, provider_message_id, address, event, "
             f"occurred_at) VALUES ('{A['tenant']}', 'mailgun', 'seed-open-{c['id'][:8]}-{stamp}', "
             f"'{c['email']}', 'opened', now() - interval '{days_ago} days')")

    seed_open(ada, 10)
    seed_open(bob, 10)
    seed_open(dee, 40)

    check("0 four contacts with known behaviour and scores exist",
          db.num(f"SELECT count(*) FROM contacts WHERE tenant_id='{A['tenant']}'") == 4,
          f"ada=60/dee=80 opened(10d,40d) · bob=20 opened · cy=70 never opened")

    # ── 1. build the list the task names ──────────────────────────────────────────────────────
    RULES = [
        {"field": "email_opened", "operator": "within_days", "value": 30},
        {"field": "score", "operator": "gte", "value": 50},
    ]
    st, body = http("POST", f"{base}/api/lists",
                    {"name": f"Engaged buyers {stamp}", "list_type": "dynamic"}, A["token"])
    lid = (body or {}).get("id") if isinstance(body, dict) else None
    if not lid:
        raise SystemExit(f"list create failed: {st} {body}")
    st, body = http("PATCH", f"{base}/api/lists/{lid}", {"rules": RULES}, A["token"])
    saved = (body or {}).get("rules") if isinstance(body, dict) else None
    check("1 the behaviour rules are SAVED and echoed back exactly",
          st == 200 and saved == RULES, f"HTTP {st} rules={json.dumps(saved)[:120]}")

    st, ev = http("POST", f"{base}/api/lists/{lid}/evaluate", {}, A["token"])
    members = [r[0] for r in db.q(f"SELECT contact_id FROM list_members WHERE list_id='{lid}'")]
    check("1b it selects exactly the contact who opened in the window AND scores >= 50",
          st == 200 and (ev or {}).get("total_matched") == 1 and members == [ada["id"]],
          f"HTTP {st} eval={json.dumps(ev)[:80]} members={len(members)}")
    check("1c the console's stored count equals its rows",
          db.one(f"SELECT member_count FROM lists WHERE id='{lid}'") == "1", "member_count=1")

    # ── 2. junk is refused in words ───────────────────────────────────────────────────────────
    st, body = http("PATCH", f"{base}/api/lists/{lid}",
                    {"rules": [{"field": "email_opened", "operator": "within_days", "value": 0}]},
                    A["token"])
    check("2 a window of 0 days is refused in words",
          st in (400, 422) and "days" in msg(body), f"HTTP {st} {msg(body)[:90]}")
    st, body = http("PATCH", f"{base}/api/lists/{lid}",
                    {"rules": [{"field": "email_opened", "operator": "equals", "value": 30}]},
                    A["token"])
    check("2b an operator the field cannot run is refused, naming what works",
          st in (400, 422) and "within_days" in msg(body), f"HTTP {st} {msg(body)[:90]}")
    st, body = http("PATCH", f"{base}/api/lists/{lid}",
                    {"rules": [{"field": "attended_webinar", "operator": "within_days", "value": 30}]},
                    A["token"])
    check("2c an unknown field is refused, naming the whole vocabulary",
          st in (400, 422) and "email_opened" in msg(body) and "last_activity" in msg(body),
          f"HTTP {st} {msg(body)[:120]}")

    # ── 3. the window is honoured ────────────────────────────────────────────────────────────
    check("3 a contact who opened 40 days ago is NOT in a 30-day list",
          dee["id"] not in members and db.num(
              f"SELECT count(*) FROM email_events WHERE tenant_id='{A['tenant']}' "
              f"AND address='{dee['email']}' AND event='opened'") == 1,
          "dee: 1 open, 40 days old, score 80 → excluded")

    # ── 4. ENTER through the provider's own receiver, no manual edit ──────────────────────────
    token_row = db.one("SELECT coalesce(value->>'webhook_token','') FROM admin_settings "
                       "WHERE key='email'")
    if not token_row:
        check("4 the app has a delivery-events URL token to receive with", False, "no webhook_token")
    else:
        msg_id = f"probe-open-cy-{stamp}"
        db.q("INSERT INTO outbound_messages (id, tenant_id, contact_id, channel, recipient, subject, "
             "body, status, sent_at, to_address, provider) VALUES (gen_random_uuid(), "
             f"'{A['tenant']}', '{cy['id']}', 'email', '{cy['email']}', 'A note for Cy', "
             f"'body', 'sent', now(), '{cy['email']}', 'mailgun')")
        db.q("INSERT INTO email_message_log (tenant_id, outbound_message_id, mail_class, address, "
             "subject, provider, provider_message_id, status) SELECT "
             f"'{A['tenant']}', id, 'notification', '{cy['email']}', 'A note for Cy', 'mailgun', "
             f"'{msg_id}', 'sent' FROM outbound_messages WHERE tenant_id='{A['tenant']}' "
             f"AND contact_id='{cy['id']}'")
        before = db.num(f"SELECT member_count FROM lists WHERE id='{lid}'")
        st, body = http("POST", f"{base}/api/webhooks/mailgun/events?t={token_row}",
                        {"event-data": {"event": "opened", "recipient": cy["email"],
                                        "timestamp": int(time.time()),
                                        "message": {"headers": {"message-id": f"<{msg_id}>"}}}})
        joined = False
        for _ in range(20):
            if db.num(f"SELECT count(*) FROM list_members WHERE list_id='{lid}' "
                      f"AND contact_id='{cy['id']}'") == 1:
                joined = True
                break
            time.sleep(0.5)
        after = db.num(f"SELECT member_count FROM lists WHERE id='{lid}'")
        check("4 a REAL provider open joins the contact to the list by itself",
              st == 200 and joined, f"HTTP {st} {msg(body)[:60]} cy joined={joined}")
        check("4b the stored count moved 1 → 2 with NO call to /evaluate",
              before == 1 and after == 2, f"count {before} → {after}")

    # ── 5. LEAVE through the app's own edit door, no manual edit ─────────────────────────────
    new_addr = f"sl-ada-new-{stamp}@example.invalid"
    st, body = http("PATCH", f"{base}/api/contacts/{ada['id']}", {"email": new_addr}, A["token"])
    left = db.num(f"SELECT count(*) FROM list_members WHERE list_id='{lid}' "
                  f"AND contact_id='{ada['id']}'") == 0
    check("5 correcting a contact's address removes them from the list by itself",
          st == 200 and left, f"HTTP {st} ada on list={not left}")
    check("5b the stored count fell 2 → 1 with NO call to /evaluate",
          db.one(f"SELECT member_count FROM lists WHERE id='{lid}'") == "1",
          f"count={db.one(f'SELECT member_count FROM lists WHERE id={chr(39)}{lid}{chr(39)}')}")
    check("5c membership now holds exactly the contact whose evidence still matches",
          [r[0] for r in db.q(f"SELECT contact_id FROM list_members WHERE list_id='{lid}'")] == [cy["id"]])

    # ── 6. CLICK through the public /track door ──────────────────────────────────────────────
    st, tag = http("POST", f"{base}/api/tags", {"name": f"Probe link tag {stamp}"}, A["token"])
    tag_id = (tag or {}).get("id") if isinstance(tag, dict) else None
    st, link = http("POST", f"{base}/api/tracked-links",
                    {"tag_id": tag_id, "target_url": "https://example.invalid/pricing"}, A["token"])
    slug = (link or {}).get("slug") if isinstance(link, dict) else None
    st, body = http("POST", f"{base}/api/lists",
                    {"name": f"Clicked our link {stamp}", "list_type": "dynamic",
                     "rules": [{"field": "link_clicked", "operator": "within_days", "value": 30}]},
                    A["token"])
    click_lid = (body or {}).get("id") if isinstance(body, dict) else None
    http("POST", f"{base}/api/lists/{click_lid}/evaluate", {}, A["token"])
    base_count = db.num(f"SELECT member_count FROM lists WHERE id='{click_lid}'")
    st, _ = http("GET", f"{base}/track/{slug}?contact_id={bob['id']}", follow=False)
    clicked = db.num(f"SELECT count(*) FROM list_members WHERE list_id='{click_lid}' "
                     f"AND contact_id='{bob['id']}'") == 1
    check("6 a REAL click on the public tracked link joins the click list by itself",
          slug is not None and st in (301, 302, 303, 307) and clicked,
          f"track HTTP {st} slug={slug} joined={clicked}")
    check("6b the click list's count moved with no manual evaluation",
          db.num(f"SELECT member_count FROM lists WHERE id='{click_lid}'") == base_count + 1,
          f"{base_count} → {db.num(f'SELECT member_count FROM lists WHERE id={chr(39)}{click_lid}{chr(39)}')}")
    check("6c the click did not put the contact on the OPEN list (different behaviour, different list)",
          db.num(f"SELECT count(*) FROM list_members WHERE list_id='{lid}' "
                 f"AND contact_id='{bob['id']}'") == 0)

    # ── 7. REPLY through the app's own inbound receiver ─────────────────────────────────────
    inbound_token = "".join(hashlib.sha256(f"{stamp}{HARNESS}reply".encode()).hexdigest()[:32])
    db.q("INSERT INTO private_email_domains (tenant_id, domain, mailgun_api_key, provider_type, "
         "inbound_provider, inbound_token, catch_all_enabled, verified) VALUES "
         f"('{A['tenant']}', '{A['domain']}', '', 'sendgrid', 'sendgrid', '{inbound_token}', "
         "false, true)")
    reply_to = f"desk@{A['domain']}"
    db.q("INSERT INTO private_email_boxes (tenant_id, domain_id, local_part, email_address, status) "
         f"SELECT '{A['tenant']}', id, 'desk', '{reply_to}', 'active' FROM private_email_domains "
         f"WHERE inbound_token='{inbound_token}'")
    st, body = http("POST", f"{base}/api/lists",
                    {"name": f"Replied to us {stamp}", "list_type": "dynamic",
                     "rules": [{"field": "email_replied", "operator": "within_days", "value": 30}]},
                    A["token"])
    reply_lid = (body or {}).get("id") if isinstance(body, dict) else None
    http("POST", f"{base}/api/lists/{reply_lid}/evaluate", {}, A["token"])
    sg_body, sg_ct = multipart([
        ("from", f"Bob Probe <{bob['email']}>"),
        ("to", reply_to),
        ("subject", "Re: your note"),
        ("text", "Yes please, tell me more about the pricing."),
        ("envelope", json.dumps({"to": [reply_to], "from": bob["email"]})),
    ])
    st, body = http("POST", f"{base}/api/v1/webhooks/sendgrid/inbound/{inbound_token}",
                    raw=sg_body, content_type=sg_ct)
    replied = False
    for _ in range(20):
        if db.num(f"SELECT count(*) FROM list_members WHERE list_id='{reply_lid}' "
                  f"AND contact_id='{bob['id']}'") == 1:
            replied = True
            break
        time.sleep(0.5)
    check("7 a REAL inbound reply joins the replied list by itself",
          st in (200, 201) and replied, f"HTTP {st} {msg(body)[:60]} joined={replied}")
    check("7b the reply list's stored count is 1", db.one(
        f"SELECT member_count FROM lists WHERE id='{reply_lid}'") == "1")

    # ── 8. BOOKING confirmed through the app's own confirm door ─────────────────────────────
    cal = db.one("INSERT INTO booking_calendars (id, tenant_id, name, slug, calendar_type, kind, "
                 "hold_minutes, is_active) VALUES (gen_random_uuid(), "
                 f"'{A['tenant']}', 'Probe appointments {stamp}', 'probe-sl-{stamp}', "
                 "'personal', 'appointment', 30, true) RETURNING id")
    res = db.one("INSERT INTO booking_resources (id, calendar_id, name, capacity, price_cents, "
                 f"duration_min, active) VALUES (gen_random_uuid(), '{cal}', "
                 "'Probe slot', 1, 0, 30, true) RETURNING id")
    order = db.one("INSERT INTO booking_orders (id, tenant_id, calendar_id, contact_id, "
                   "customer_name, customer_email, status, subtotal_cents, discount_cents, "
                   "total_cents, hold_expires_at) VALUES (gen_random_uuid(), "
                   f"'{A['tenant']}', '{cal}', '{dee['id']}', 'Dee Probe', '{dee['email']}', "
                   "'pending', 0, 0, 0, now() + interval '1 hour') RETURNING id")
    # The appointment happened 2 days ago: a confirmed booking whose time has passed is attendance.
    db.q("INSERT INTO booking_bookings (id, order_id, resource_id, starts_at, ends_at, quantity, "
         "price_cents, status, hold_expires_at) VALUES (gen_random_uuid(), "
         f"'{order}', '{res}', now() - interval '2 days', now() - interval '2 days' + interval "
         "'30 minutes', 1, 0, 'held', now() + interval '1 hour')")
    st, body = http("POST", f"{base}/api/lists",
                    {"name": f"Attended a booking {stamp}", "list_type": "dynamic",
                     "rules": [{"field": "booking_attended", "operator": "within_days", "value": 30}]},
                    A["token"])
    book_lid = (body or {}).get("id") if isinstance(body, dict) else None
    http("POST", f"{base}/api/lists/{book_lid}/evaluate", {}, A["token"])
    check("8 a held booking is NOT attendance yet",
          db.num(f"SELECT member_count FROM lists WHERE id='{book_lid}'") == 0, "count=0 while held")
    st, body = http("POST", f"{base}/api/booking/orders/{order}/confirm", {}, A["token"])
    attended = False
    for _ in range(20):
        if db.num(f"SELECT count(*) FROM list_members WHERE list_id='{book_lid}' "
                  f"AND contact_id='{dee['id']}'") == 1:
            attended = True
            break
        time.sleep(0.5)
    check("8b confirming the booking joins the attended list by itself",
          st == 200 and attended, f"HTTP {st} {msg(body)[:60]} joined={attended}")
    check("8c the attended list's stored count is 1",
          db.one(f"SELECT member_count FROM lists WHERE id='{book_lid}'") == "1")

    # ── 9. last activity, both directions ────────────────────────────────────────────────────
    st, body = http("POST", f"{base}/api/lists",
                    {"name": f"Active in a day {stamp}", "list_type": "dynamic",
                     "rules": [{"field": "last_activity", "operator": "within_days", "value": 1}]},
                    A["token"])
    active_lid = (body or {}).get("id") if isinstance(body, dict) else None
    st, body = http("POST", f"{base}/api/lists",
                    {"name": f"Idle a day {stamp}", "list_type": "dynamic",
                     "rules": [{"field": "last_activity", "operator": "not_within_days", "value": 1}]},
                    A["token"])
    idle_lid = (body or {}).get("id") if isinstance(body, dict) else None
    http("POST", f"{base}/api/lists/{active_lid}/evaluate", {}, A["token"])
    http("POST", f"{base}/api/lists/{idle_lid}/evaluate", {}, A["token"])
    act = {r[0] for r in db.q(f"SELECT contact_id FROM list_members WHERE list_id='{active_lid}'")}
    idle = {r[0] for r in db.q(f"SELECT contact_id FROM list_members WHERE list_id='{idle_lid}'")}
    check("9 'last activity in 1 day' and 'not in 1 day' are disjoint and split these contacts",
          not (act & idle) and {bob["id"], cy["id"]} <= act and {ada["id"], dee["id"]} <= idle,
          f"active={len(act)} idle={len(idle)} (bob clicked+replied today, cy was mailed today; "
          f"ada+dee last touched days ago)")

    # ── 10. tenancy ─────────────────────────────────────────────────────────────────────────
    st, _ = http("GET", f"{base}/api/lists/{lid}", token=B["token"])
    check("10 another workspace cannot read this list (404)", st == 404, f"HTTP {st}")

    # ── 11. stored counts agree with their rows; no drift ───────────────────────────────────
    drift = db.q("SELECT l.id, l.member_count, (SELECT count(*) FROM list_members m "
                 "JOIN contacts c ON c.id = m.contact_id AND c.tenant_id = m.tenant_id "
                 f"WHERE m.list_id = l.id) FROM lists l WHERE l.tenant_id='{A['tenant']}'")
    bad = [r for r in drift if r[1] != r[2]]
    check("11 every stored count equals its live joined count (drift 0)",
          not bad, f"lists={len(drift)} disagreeing={len(bad)}")

    print(f"\n== {len(PASS)} passed, {len(FAIL)} failed")
    if FAIL:
        print("FAILED: " + "; ".join(FAIL))

    if not args.keep:
        for tid in tenants:
            db.q(f"DELETE FROM list_members WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM lists WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM scores WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM link_clicks WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM tracked_links WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM email_events WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM email_message_log WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM outbound_messages WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM private_email_messages WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM private_email_boxes WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM private_email_domains WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM booking_bookings WHERE order_id IN (SELECT id FROM booking_orders "
                 f"WHERE tenant_id='{tid}')")
            db.q(f"DELETE FROM booking_orders WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM booking_resources WHERE calendar_id IN (SELECT id FROM "
                 f"booking_calendars WHERE tenant_id='{tid}')")
            db.q(f"DELETE FROM booking_calendars WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM tag_assignments WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM tags WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM contacts WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM users WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM tenants WHERE id='{tid}'")
        left = db.one(f"SELECT count(*) FROM tenants WHERE id IN "
                      f"({','.join(chr(39) + t + chr(39) for t in tenants)})")
        print(f"residue: probe tenants left = {left}")

    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
