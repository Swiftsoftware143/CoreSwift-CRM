#!/usr/bin/env python3
"""booking-ad-flow-acceptance — CARD 19 (kanban t_1064fdee): the ad AFTER the instructions go out.

Proves, on a RUNNING deployment and against throwaway rows inside a real tenant:

  A  API      confirming an inventory booking with "how sponsors send their ad" queues the
              instruction email, mints the calendar's inbound reply key, remembers the queued
              message, marks the booking Waiting for ad, and the slot board's orders list carries
              the ad status.
  1  INBOUND  a sponsor's reply with a photo is matched BY THREAD to that booking: the photo lands
              on the booking, the ad becomes Received, and the reminders no longer chase it.
  2  INBOUND  a stranger's email matches nothing and waits in "Needs sorting"; a person puts it on
              a booking (assign) and a second one is dismissed with its files gone.
  3  INBOUND  the booking number in the subject matches; the sender address matches when it is the
              only booking of that calendar still expecting an ad.
  4  MCP      the four ad tools are offered; the tray reads; approval both ways is enforced — our
              team's design cannot be approved until the sponsor approves it, and the sponsor's
              own answer on their private page moves it to Sponsor approved.
  5  DEADLINE no ad by the deadline: run on the basic details, move to the next open date (the
              booking really moves), or refund (the slot opens again when asked).
  Z  every probe row is removed (counts back to zero).

    python3 scripts/booking-ad-flow-acceptance.py
    python3 scripts/booking-ad-flow-acceptance.py --base http://127.0.0.1:8084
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

PASS: list[str] = []
FAIL: list[str] = []
ENV_FILE = "/etc/swift/env/coreswift.env"

PNG_1X1 = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
)


def env(name: str) -> str:
    for line in open(ENV_FILE):
        line = line.strip()
        if line.startswith(name + "="):
            return line.split("=", 1)[1].strip().strip('"').strip("'")
    raise SystemExit(f"{name} missing")


DB = env("MIGRATION_DATABASE_URL")
SECRET = env("JWT_SECRET")


def sql(q: str) -> str:
    r = subprocess.run(
        ["psql", DB, "-tAF|", "-v", "ON_ERROR_STOP=1", "-c", q],
        capture_output=True, text=True,
    )
    if r.returncode != 0:
        raise SystemExit("psql: " + r.stderr.strip()[:400])
    return r.stdout.strip()


def one(q: str) -> str:
    out = sql(q)
    return out.splitlines()[0] if out else ""


def b64(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).decode().rstrip("=")


def mint(uid: str, tid: str, role: str) -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": uid, "aid": tid, "role": role,
                           "exp": now + 900, "iat": now, "aud": None, "iss": None},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(SECRET.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def call(base: str, method: str, path: str, token: str | None = None, body=None,
         raw: bytes | None = None, ctype: str | None = None):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    hdr = {"Accept": "application/json"}
    if ctype:
        hdr["Content-Type"] = ctype
    elif data is not None:
        hdr["Content-Type"] = "application/json"
    if token:
        hdr["Authorization"] = "Bearer " + token
    req = urllib.request.Request(base + path, data=data, method=method, headers=hdr)
    try:
        with urllib.request.urlopen(req, timeout=40) as r:
            txt = r.read().decode()
            return r.status, (json.loads(txt) if txt.strip()[:1] in "{[" else {"raw": txt[:300]})
    except urllib.error.HTTPError as e:
        txt = e.read().decode()
        try:
            return e.code, json.loads(txt)
        except Exception:
            return e.code, {"error": txt[:300]}


def multipart(fields: dict, files: list):
    boundary = "----probe" + uuid.uuid4().hex
    out = []
    for k, v in fields.items():
        out.append(
            f'--{boundary}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode()
        )
    for name, fname, ctype, data in files:
        out.append(
            f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"; filename="{fname}"\r\n'
            f"Content-Type: {ctype}\r\n\r\n".encode() + data + b"\r\n"
        )
    out.append(f"--{boundary}--\r\n".encode())
    return b"".join(out), "multipart/form-data; boundary=" + boundary


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("  PASS " if ok else "  FAIL ") + name + (f"  [{detail}]" if detail else ""))


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    a = ap.parse_args()
    base = a.base.rstrip("/")

    owner = one("SELECT id||'|'||tenant_id||'|'||role FROM users "
                "WHERE is_active AND role='owner' ORDER BY created_at LIMIT 1")
    uid, tenant, role = owner.split("|")
    tok = mint(uid, tenant, role)

    S = uuid.uuid4().hex[:8].upper()
    cal, res = str(uuid.uuid4()), str(uuid.uuid4())
    slug = "probe-ad-" + S.lower()
    key_id = str(uuid.uuid4())
    mcp_key = "csk_" + uuid.uuid4().hex + uuid.uuid4().hex
    mcp_hash = hashlib.sha256(mcp_key.encode()).hexdigest()
    orders: list[str] = []
    booking_ids: list[str] = []
    slots: list[str] = []
    outbound: list[str] = []

    settings = {
        "ad_mail": {
            "mode": "email",
            "to": "ads-probe@example.invalid",
            "due_days": 2,
        }
    }

    def new_order(label: str, slot_id: str | None = None, starts: str | None = None) -> tuple[str, str]:
        oid, bid = str(uuid.uuid4()), str(uuid.uuid4())
        email = f"sponsor-{label.lower()}-{S.lower()}@example.invalid"
        start = starts or "(now() + interval '10 days')"
        sql(
            "INSERT INTO booking_orders (id, tenant_id, calendar_id, customer_name, customer_email,"
            " status, subtotal_cents, discount_cents, total_cents, hold_expires_at, notes) VALUES "
            f"('{oid}','{tenant}','{cal}','Probe {label} Sponsor','{email}','pending',5000,0,5000,"
            "now() + interval '30 minutes','probe')"
        )
        slot_sql = f"'{slot_id}'" if slot_id else "NULL"
        sql(
            "INSERT INTO booking_bookings (id, tenant_id, order_id, resource_id, slot_id, starts_at,"
            " ends_at, quantity, price_cents, status, hold_expires_at, meta) VALUES "
            f"('{bid}','{tenant}','{oid}','{res}',{slot_sql},{start},"
            f"{start} + interval '1 day',1,5000,'held',now() + interval '30 minutes','{{}}'::jsonb)"
        )
        orders.append(oid)
        booking_ids.append(bid)
        return oid, bid

    def confirm(oid: str):
        st, js = call(base, "POST", f"/api/booking/orders/{oid}/confirm", tok, {})
        # on_confirmed is spawned: wait for the booking to be marked before acting on it
        for _ in range(20):
            if meta_of(oid, "ad_status") == "waiting_for_ad":
                break
            time.sleep(1)
        return st, js

    def meta_of(oid: str, key: str) -> str:
        return one(
            "SELECT coalesce((SELECT string_agg(coalesce(meta->>'" + key + "',''), ',') "
            "FROM booking_bookings WHERE order_id='" + oid + "' AND status <> 'cancelled'),'')"
        )

    def mail_reply(key: str, frm: str, subject: str, body: str, mid: str,
                   in_reply_to: str | None = None, attach: bool = True):
        fields = {"from": frm, "subject": subject, "body-plain": body, "message-id": mid}
        if in_reply_to:
            fields["In-Reply-To"] = in_reply_to
        files = [("attachment-1", "logo.png", "image/png", PNG_1X1)] if attach else []
        raw, ctype = multipart(fields, files)
        return call(base, "POST", f"/api/public/booking/ad-reply/{key}", None, raw=raw, ctype=ctype)

    def mcp(method: str, params: dict):
        st, js = call(base, "POST", "/api/mcp",
                      mcp_key, {"jsonrpc": "2.0", "id": 1, "method": method, "params": params},
                      ctype="application/json")
        return js or {}

    def mcp_tool(name: str, args: dict):
        res = mcp("tools/call", {"name": name, "arguments": args})
        txt = (((res.get("result") or {}).get("content") or [{}])[0]).get("text", "")
        try:
            return json.loads(txt)
        except Exception:
            return {"raw": txt, "error": (res.get("error") or {}).get("message", "")}

    print(f"\nprobe fixture: calendar {cal} slug {slug}")
    sql(
        "INSERT INTO booking_calendars (id, tenant_id, name, slug, kind, timezone, currency,"
        " hold_minutes, settings, is_active) VALUES "
        f"('{cal}','{tenant}','Probe ad flow {S}','{slug}','inventory','America/New_York','USD',10,"
        f"'{json.dumps(settings)}'::jsonb,true)"
    )
    sql(
        "INSERT INTO booking_resources (id, calendar_id, tenant_id, name, capacity, price_cents,"
        " duration_min, slot_interval_min, buffer_min, min_notice_min, active) VALUES "
        f"('{res}','{cal}','{tenant}','Probe position {S}',1,5000,60,60,0,0,true)"
    )
    sql(
        "INSERT INTO personal_api_keys (id, tenant_id, user_id, name, key_hash, key_prefix,"
        f" is_active, api_role) VALUES ('{key_id}','{tenant}','{uid}','probe-ad-{S}','{mcp_hash}',"
        f"'{mcp_key[:12]}',true,'workspace')"
    )

    try:
        # ── A: the instructions go out and everything records itself ─────────────────────────
        o1, _ = new_order("One")
        st, _ = confirm(o1)
        check("A1 confirm answers 200", st == 200, f"HTTP {st}")
        st_wait = ""
        for _ in range(20):
            st_wait = meta_of(o1, "ad_status")
            if st_wait == "waiting_for_ad":
                break
            time.sleep(1)
        check("A2 booking marked Waiting for ad", st_wait == "waiting_for_ad", st_wait)
        tokrow = one(f"SELECT coalesce(ad_form_token,'') FROM booking_orders WHERE id='{o1}'")
        outid = one(f"SELECT coalesce(ad_mail_outbound_id::text,'') FROM booking_orders WHERE id='{o1}'")
        check("A3 private form token and queued message recorded", bool(tokrow) and bool(outid),
              f"token={bool(tokrow)} outbound={bool(outid)}")
        if outid:
            outbound.append(outid)
        inkey = one(f"SELECT coalesce(ad_inbound_key,'') FROM booking_calendars WHERE id='{cal}'")
        check("A4 calendar has its own inbound reply key", inkey.startswith("adr_"), inkey[:12])
        num1 = one(f"SELECT upper(substr(replace(id::text,'-',''),1,8)) FROM booking_orders WHERE id='{o1}'")
        subj = one(f"SELECT coalesce(subject,'') FROM outbound_messages WHERE id='{outid}'")
        check("A5 instruction email carries the booking number", num1 in subj, subj[:70])
        st, js = call(base, "GET", f"/api/booking/calendars/{cal}/orders", tok)
        row = next((x for x in (js or []) if str(x.get("id")) == o1), {}) if isinstance(js, list) else {}
        ad = row.get("ad") or {}
        check("A6 slot board row shows the ad as Waiting for ad",
              st == 200 and ad.get("status") == "waiting_for_ad" and ad.get("label") == "Waiting for ad",
              f"HTTP {st} {ad}")

        # the provider's Message-Id attaches to the queued row once it is sent (simulated)
        thread_id = f"<thread-{S.lower()}@probe.example.invalid>"
        if outid:
            sql(f"UPDATE outbound_messages SET message_id='{thread_id}', status='sent' "
                f"WHERE id='{outid}'")

        # ── 1: the sponsor's reply lands on the booking BY THREAD ────────────────────────────
        st, js = mail_reply(
            inkey, "Sponsor One <" + one(f"SELECT customer_email FROM booking_orders WHERE id='{o1}'") + ">",
            "Re: What to send for your ad", "Here is my logo, thanks.",
            f"<reply-{S.lower()}-1@probe.example.invalid>", in_reply_to=thread_id)
        check("1a reply matched by thread", st == 200 and js.get("matched") is True
              and js.get("match_method") == "thread" and js.get("order_id") == o1,
              f"HTTP {st} matched={js.get('matched')} via={js.get('match_method')} files={js.get('files_saved')}")
        check("1b the photo is on the booking", js.get("files_saved") == 1,
              f"files_saved={js.get('files_saved')} refused={js.get('refused')}")
        check("1c ad is now Received", meta_of(o1, "ad_status") == "received", meta_of(o1, "ad_status"))
        frow = one(
            "SELECT coalesce(string_agg(filename||':'||source||':'||content_type,','),'') "
            f"FROM booking_ad_files WHERE order_id='{o1}'"
        )
        check("1d file row: email source, sniffed PNG", "logo.png:email:image/png" in frow, frow[:80])
        chase = one(
            "SELECT count(*) FROM booking_orders o JOIN booking_calendars c ON c.id=o.calendar_id "
            "JOIN booking_bookings b ON b.order_id=o.id AND b.status <> 'cancelled' "
            "WHERE o.id='" + o1 + "' AND o.status='confirmed' AND c.kind='inventory' "
            "GROUP BY o.id HAVING coalesce(max(b.meta->>'ad_status'),'')='waiting_for_ad'"
        )
        check("1e the reminders no longer chase this booking", chase == "", f"still-chased={chase}")

        # ── 2: an email that matches nothing waits in Needs sorting ──────────────────────────
        st, js = mail_reply(inkey, "Stranger <someone@example.invalid>", "Invoice question",
                            "Please send my invoice.", f"<reply-{S.lower()}-2@probe.example.invalid>")
        check("2a a stranger's email matches nothing", st == 200 and js.get("matched") is False
              and js.get("status") == "needs_sorting",
              f"HTTP {st} matched={js.get('matched')} status={js.get('status')} via={js.get('match_method')}")
        reply2 = js.get("reply_id")
        st, tray = call(base, "GET", f"/api/booking/calendars/{cal}/ad-replies", tok)
        waiting = [r for r in (tray.get("needs_sorting") or []) if str(r.get("reply_id")) == str(reply2)]
        check("2b tray lists it with the calendar's reply address",
              st == 200 and len(waiting) == 1 and str(tray.get("inbound_address", "")).endswith(inkey),
              f"HTTP {st} waiting={len(tray.get('needs_sorting') or [])}")
        st, js = call(base, "POST", f"/api/booking/ad-replies/{reply2}/assign", tok, {"order_id": o1})
        check("2c a person puts it on a booking", st == 200 and js.get("status") == "matched",
              f"HTTP {st} {js.get('error', '')}")
        moved = one(f"SELECT count(*) FROM booking_ad_files WHERE reply_id='{reply2}' AND order_id='{o1}'")
        check("2d its file moved onto that booking", moved == "1", f"moved={moved}")

        st, js = mail_reply(inkey, "Spam <spam@example.invalid>", "Cheap watches",
                            "Buy now", f"<reply-{S.lower()}-3@probe.example.invalid>")
        reply3 = js.get("reply_id")
        st, js = call(base, "POST", f"/api/booking/ad-replies/{reply3}/dismiss", tok, {})
        st2, wait3 = one(f"SELECT status FROM booking_ad_replies WHERE id='{reply3}'"), \
            one(f"SELECT count(*) FROM booking_ad_files WHERE reply_id='{reply3}'")
        check("2e a dismissed reply goes away with its files",
              st == 200 and st2 == "dismissed" and wait3 == "0", f"{st2} files={wait3}")

        # ── 3: booking number, then sender ────────────────────────────────────────────────────
        o2, _ = new_order("Two")
        confirm(o2)
        num2 = one(f"SELECT upper(substr(replace(id::text,'-',''),1,8)) FROM booking_orders WHERE id='{o2}'")
        st, js = mail_reply(inkey, "Other Address <other@example.invalid>",
                            f"My ad for booking {num2}", "Art attached.",
                            f"<reply-{S.lower()}-4@probe.example.invalid>")
        check("3a booking number in the subject matches", st == 200 and js.get("order_id") == o2
              and js.get("match_method") == "booking_number",
              f"via={js.get('match_method')} order={js.get('order_id') == o2}")

        o3, _ = new_order("Three")
        confirm(o3)
        em3 = one(f"SELECT customer_email FROM booking_orders WHERE id='{o3}'")
        st, js = mail_reply(inkey, f"Someone <{em3}>", "my ad", "Here you go.",
                            f"<reply-{S.lower()}-5@probe.example.invalid>")
        check("3b the sender address matches its only waiting booking", st == 200
              and js.get("order_id") == o3 and js.get("match_method") == "sender",
              f"via={js.get('match_method')} order={js.get('order_id') == o3}")

        # ── 4: MCP door + approval both ways ────────────────────────────────────────────────
        names: list[str] = []
        cursor = None
        for _ in range(40):
            page = mcp("tools/list", {"cursor": cursor} if cursor else {})
            pr = page.get("result") or {}
            names += [t["name"] for t in (pr.get("tools") or [])]
            cursor = pr.get("nextCursor")
            if not cursor:
                break
        want = ["coreswift_booking_ad_tray", "coreswift_booking_ad_review",
                "coreswift_booking_ad_sort", "coreswift_booking_ad_deadline"]
        check("4a MCP offers the four ad tools", all(w in names for w in want),
              ", ".join(w for w in want if w in names))

        tray = mcp_tool("coreswift_booking_ad_tray", {"calendar_id": cal})
        check("4b MCP tray reads the calendar's inbound address and bookings",
              str(tray.get("inbound_address", "")).endswith(inkey)
              and any(str(o.get("order_id")) == o1 for o in (tray.get("orders") or [])),
              f"orders={len(tray.get('orders') or [])}")

        r = mcp_tool("coreswift_booking_ad_review", {"order_id": o1, "action": "being_designed"})
        check("4c our team marks the ad as being designed", r.get("status") == "being_designed", str(r.get("status")))
        bad = mcp_tool("coreswift_booking_ad_review", {"order_id": o1, "action": "approve"})
        check("4d our approval is refused until the sponsor approves a design we made",
              "sponsor has to approve" in json.dumps(bad).lower(), json.dumps(bad)[:90])
        r = mcp_tool("coreswift_booking_ad_review", {"order_id": o1, "action": "send_to_sponsor"})
        check("4e design sent to the sponsor (email queued)", r.get("status") == "waiting_for_approval"
              and r.get("emailed") is True, f"{r.get('status')} emailed={r.get('emailed')}")

        st, js = call(base, "POST", f"/api/public/booking/ad/{tokrow}/decision", None,
                      raw=b"approve=1&note=", ctype="application/x-www-form-urlencoded")
        check("4f the sponsor approves on their private page", st == 200
              and js.get("status") == "sponsor_approved", f"HTTP {st} {js.get('status')}")
        r = mcp_tool("coreswift_booking_ad_review", {"order_id": o1, "action": "approve"})
        check("4g our approval then lands", r.get("status") == "approved", str(r.get("status")))
        r = mcp_tool("coreswift_booking_ad_review", {"order_id": o1, "action": "published"})
        check("4h the ad is marked published", r.get("status") == "published", str(r.get("status")))
        r = mcp_tool("coreswift_booking_ad_review",
                     {"order_id": o3, "action": "decline", "note": "Please make the logo bigger"})
        check("4i sending an ad back records it and emails the sponsor",
              r.get("status") == "declined" and r.get("emailed") is True,
              f"{r.get('status')} emailed={r.get('emailed')}")
        r = mcp_tool("coreswift_booking_ad_review", {"order_id": o1, "action": "approve"})
        check("4j an approved ad cannot be approved twice", "already approved" in json.dumps(r).lower(),
              json.dumps(r)[:80])

        # ── 5: no ad by the deadline ────────────────────────────────────────────────────────
        o4, _ = new_order("Four")
        confirm(o4)
        st, js = call(base, "POST", f"/api/booking/orders/{o4}/ad/missing-choice", tok,
                      {"choice": "basic_details"})
        check("5a run it on the basic details", st == 200 and js.get("status") == "approved",
              f"HTTP {st} {js.get('status')}")
        check("5b the basic-details flag is stored",
              meta_of(o4, "ad_use_basic_details") == "true", meta_of(o4, "ad_use_basic_details"))

        s1, s2 = str(uuid.uuid4()), str(uuid.uuid4())
        slots += [s1, s2]
        sql(
            "INSERT INTO booking_slots (id, resource_id, starts_at, ends_at, capacity, price_cents,"
            f" label, status, tenant_id) VALUES "
            f"('{s1}','{res}',now() + interval '20 days', now() + interval '21 days',1,5000,'first','open','{tenant}'),"
            f"('{s2}','{res}',now() + interval '27 days', now() + interval '28 days',1,5000,'next','open','{tenant}')"
        )
        o5, b5 = new_order("Five", slot_id=s1, starts="(now() + interval '20 days')")
        confirm(o5)
        st, js = call(base, "POST", f"/api/booking/orders/{o5}/ad/missing-choice", tok,
                      {"choice": "next_date"})
        moved_to = one(f"SELECT coalesce(slot_id::text,'') FROM booking_bookings WHERE id='{b5}'")
        st5 = meta_of(o5, "ad_status")
        check("5c move to the next open date really moves it",
              st == 200 and moved_to == s2 and st5 == "waiting_for_ad",
              f"HTTP {st} slot={moved_to == s2} ad={st5}")
        check("5d the old reminder flags were cleared for the new date",
              meta_of(o5, "ad_rem2") == "" and meta_of(o5, "ad_missing") == "",
              f"rem2={meta_of(o5, 'ad_rem2')} missing={meta_of(o5, 'ad_missing')}")

        o6, _ = new_order("Six")
        confirm(o6)
        st, js = call(base, "POST", f"/api/booking/orders/{o6}/ad/missing-choice", tok,
                      {"choice": "refund", "release_spot": True})
        ost = one(f"SELECT status FROM booking_orders WHERE id='{o6}'")
        check("5e refund with release opens the placement again",
              st == 200 and ost == "cancelled", f"HTTP {st} order={ost}")

        o7, _ = new_order("Seven")
        confirm(o7)
        st, js = call(base, "POST", f"/api/booking/orders/{o7}/ad/missing-choice", tok,
                      {"choice": "refund", "release_spot": False})
        ost = one(f"SELECT status FROM booking_orders WHERE id='{o7}'")
        check("5f refund keeping the slot held leaves the booking in place",
              st == 200 and ost != "cancelled", f"HTTP {st} order={ost}")

        r = mcp_tool("coreswift_booking_ad_deadline", {"order_id": o6, "choice": "basic_details"})
        check("5g a cancelled booking is refused the deadline choice",
              "cancelled" in json.dumps(r).lower(), json.dumps(r)[:80])
    except Exception as e:  # noqa: BLE001
        check("Z unexpected error", False, str(e)[:200])
    finally:
        # ── Z: remove every probe row, by the ids we captured ───────────────────────────────
        def try_sql(q: str) -> None:
            try:
                sql(q)
            except SystemExit as e:  # never let one bad delete stop the sweep
                print("cleanup step failed:", str(e)[:160])

        if orders:
            inlist = ",".join("'" + o + "'" for o in orders)
            try_sql(f"DELETE FROM booking_ad_files WHERE order_id IN ({inlist})")
            blist = ",".join("'" + b + "'" for b in booking_ids)
            try_sql(f"DELETE FROM booking_reminder_sends WHERE booking_id IN ({blist})")
            try_sql(f"DELETE FROM booking_bookings WHERE order_id IN ({inlist})")
        try_sql(f"DELETE FROM booking_ad_replies WHERE calendar_id='{cal}'")
        try_sql(f"DELETE FROM booking_ad_files WHERE tenant_id='{tenant}' AND reply_id IS NOT NULL "
                f"AND reply_id NOT IN (SELECT id FROM booking_ad_replies)")
        if orders:
            try_sql(f"DELETE FROM booking_orders WHERE id IN "
                    f"({','.join(chr(39) + o + chr(39) for o in orders)})")
        try_sql("DELETE FROM outbound_messages WHERE to_address LIKE "
                "'sponsor-%@example.invalid' OR to_address LIKE 'ads-probe%'")
        for sl in slots:
            try_sql(f"DELETE FROM booking_slots WHERE id='{sl}'")
        try_sql(f"DELETE FROM booking_resources WHERE id='{res}'")
        try_sql(f"DELETE FROM booking_calendars WHERE id='{cal}'")
        try_sql(f"DELETE FROM personal_api_keys WHERE id='{key_id}'")
        try:
            left = one(
                f"SELECT (SELECT count(*) FROM booking_calendars WHERE id='{cal}')||'/'||"
                f"(SELECT count(*) FROM booking_ad_replies WHERE calendar_id='{cal}')||'/'||"
                f"(SELECT count(*) FROM booking_orders WHERE calendar_id='{cal}')||'/'||"
                f"(SELECT count(*) FROM booking_resources WHERE id='{res}')||'/'||"
                f"(SELECT count(*) FROM personal_api_keys WHERE id='{key_id}')"
            )
            check("Z every probe row removed", left == "0/0/0/0/0", left)
            out_left = one("SELECT count(*) FROM outbound_messages WHERE to_address LIKE "
                           "'sponsor-%@example.invalid' OR to_address LIKE 'ads-probe%'")
            check("Z probe emails removed from the queue", out_left == "0", f"left={out_left}")
        except SystemExit as e:
            check("Z residue check ran", False, str(e)[:120])

    print(f"\n{len(PASS)} passed, {len(FAIL)} failed")
    return 1 if FAIL else 0


if __name__ == "__main__":
    sys.exit(main())
