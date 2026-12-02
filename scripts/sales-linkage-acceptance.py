#!/usr/bin/env python3
"""Link sales to the person who bought them — live acceptance (kanban t_939b2e68).

Proves, against the running container and its real database:

  1. CENSUS before and after, per table, so the gap is measured rather than described.
  2. A booking whose email matches EXACTLY ONE contact is linked at the mark-paid door, recorded as
     linked_by='email' with the time and the address that matched — and the sale reaches the ledger
     (a purchases row for that contact), so the lifetime figure counts it. Evidence pair printed.
  3. AMBIGUOUS stays unlinked: the row's phone matches two contacts on the account, so nothing is
     linked, the money is not recorded, and the operator is told why in words.
  4. A HARNESS/RESERVED address is never used as evidence: the same phone that would have matched one
     contact is ignored because the order's address belongs to the fleet's test class.
  5. ASKED IN THE SAME STEP: a sale that names nobody is marked paid by naming the contact in the same
     request, and the row records that a PERSON chose it (linked_by='operator'). A contact belonging to
     another workspace is refused.
  6. The WON-DEAL door refuses a deal that names nobody, in words that name the deal and the remedy,
     and leaves the deal exactly where it was; with a contact it closes and feeds the ledger.
  7. THE FIGURE DISCLOSES THE GAP: the lifetime-value caption is absent on a clean account, appears
     the moment a paid sale recorded without a contact exists, and disappears when that row does.
  8. Tenancy: the other workspace's figure discloses only its own rows and cannot read this one.
  9. The migration's own backfill, executed against probe rows inside a ROLLED BACK transaction, links
     the exact-match order and leaves the ambiguous one alone.
 10. Nothing on live was silently relinked; every probe row removed; residue 0.

Probe addresses use `@probe.local`: the fleet's sink convention, NOT in the synthetic-requester list
(so the link rule can be exercised) and not a routable mailbox (so no human can be mailed). Nothing in
the booking module sends mail at all.

Run:  python3 scripts/sales-linkage-acceptance.py [--keep]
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
from urllib.parse import unquote, urlparse

HARNESS = "t_939b2e68"
MIGRATION = "/opt/swift/apps/CoreSwift-CRM/migrations/252_sales_link_contacts.sql"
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


def http(method, url, body=None, token=None, timeout=60):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    req.add_header("User-Agent", "Mozilla/5.0 (coreswift-sales-linkage-acceptance/1)")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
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
        for k in ("message", "error", "detail"):
            v = body.get(k)
            if isinstance(v, str) and v.strip():
                return v[:limit]
    return str(body)[:limit]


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
            capture_output=True, text=True, timeout=180)
        if out.returncode != 0:
            raise SystemExit(f"SQL failed: {out.stderr.strip()[:600]}\n--- {sql[:400]}")
        return [line.split("\x1f") for line in out.stdout.splitlines() if line.strip()]

    def script(self, sql: str) -> str:
        """Multi-statement script, returns raw stdout."""
        out = subprocess.run(
            ["docker", "exec", "-i", "-e", f"PGPASSWORD={self.password}", self.db_container,
             "psql", "-U", self.user, "-d", self.name, "-At", "-F", "|", "-q",
             "-v", "ON_ERROR_STOP=1"],
            input=sql, capture_output=True, text=True, timeout=180)
        if out.returncode != 0:
            raise SystemExit(f"SQL script failed: {out.stderr.strip()[:800]}")
        return out.stdout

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

    print(f"== Sales linked to contacts — live acceptance @ {base} ({stamp})")
    st, _ = http("GET", f"{base}/api/ready")
    if st != 200:
        print(f"FAIL  app is not ready: /api/ready answered {st}")
        return 1

    # ── 1. CENSUS, before ────────────────────────────────────────────────────────────────────
    def census() -> str:
        return db.one(
            "SELECT format("
            "'booking_orders %s total/%s linked/%s unlinked · opportunities %s/%s/%s · "
            "purchases %s/%s/%s · slot_bookings %s/%s/%s',"
            " (SELECT count(*) FROM booking_orders),"
            " (SELECT count(*) FROM booking_orders WHERE contact_id IS NOT NULL),"
            " (SELECT count(*) FROM booking_orders WHERE contact_id IS NULL),"
            " (SELECT count(*) FROM opportunities),"
            " (SELECT count(*) FROM opportunities WHERE contact_id IS NOT NULL),"
            " (SELECT count(*) FROM opportunities WHERE contact_id IS NULL),"
            " (SELECT count(*) FROM purchases),"
            " (SELECT count(*) FROM purchases WHERE contact_id IS NOT NULL),"
            " (SELECT count(*) FROM purchases WHERE contact_id IS NULL),"
            " (SELECT count(*) FROM slot_bookings),"
            " (SELECT count(*) FROM slot_bookings WHERE contact_id IS NOT NULL),"
            " (SELECT count(*) FROM slot_bookings WHERE contact_id IS NULL))")

    before = census()
    note(f"CENSUS before: {before}")
    probe_array = "ARRAY[]::uuid[]"  # filled in after the workspaces exist
    unlinked_live_before = db.num(
        f"SELECT count(*) FROM booking_orders WHERE contact_id IS NULL AND tenant_id <> ALL({probe_array})")

    # ── probe workspaces ────────────────────────────────────────────────────────────────────
    def new_probe(tag: str, name: str) -> dict:
        tid = db.one("INSERT INTO tenants (name, slug, probe_harness) "
                     f"VALUES ('{name} {stamp}', 'probe-slk-{tag}-{stamp}', '{HARNESS}') RETURNING id")
        tenants.append(tid)
        uid = db.one("INSERT INTO users (tenant_id, email, password_hash, name) "
                     f"VALUES ('{tid}', 'probe-slk-{tag}-{stamp}@example.invalid', 'x', '{name} Owner') "
                     "RETURNING id")
        return {"tenant": tid, "user": uid, "token": jwt(db.secret, uid, tid)}

    A = new_probe("a", "Meridian Studio")
    B = new_probe("b", "Other Workspace")
    print(f"probe A {A['tenant']}   probe B {B['tenant']}")

    def new_contact(ws: dict, tag: str, first: str, phone: str | None = None) -> dict:
        addr = f"link{tag}-{stamp}@probe.local"
        body = {"first_name": first, "last_name": "Whitmore", "email": addr}
        if phone:
            body["phone"] = phone
        st, resp = http("POST", f"{base}/api/contacts", body, ws["token"])
        cid = (resp or {}).get("id") if isinstance(resp, dict) else None
        if not cid:
            raise SystemExit(f"contact create failed: {st} {resp}")
        stored_phone = db.one(f"SELECT coalesce(phone,'-') FROM contacts WHERE id='{cid}'")
        return {"id": cid, "email": addr, "phone": stored_phone}

    SHARED_PHONE = "+1 305 555 0177"
    dana = new_contact(A, "dana", "Dana")                       # the buyer an order will name
    eve = new_contact(A, "eve", "Eve", SHARED_PHONE)            # shares a phone -> ambiguity
    frank = new_contact(A, "frank", "Frank", SHARED_PHONE)      # shares it too
    gina = new_contact(A, "gina", "Gina", "+1 305 555 0188")    # the number a harness order carries
    chosen = new_contact(A, "hal", "Hal")                       # picked by a person at the door
    other = new_contact(B, "ivy", "Ivy")                        # the other workspace's contact

    calendar = db.one("INSERT INTO booking_calendars (tenant_id, name, slug, currency) "
                      f"VALUES ('{A['tenant']}', 'Probe calendar {stamp}', 'probe-cal-{stamp}', 'usd') "
                      "RETURNING id")

    def new_order(email: str, phone: str | None, cents: int, name: str = "Dana Whitmore") -> str:
        ph = "NULL" if phone is None else "'" + phone + "'"
        return db.one(
            "INSERT INTO booking_orders (tenant_id, calendar_id, customer_name, customer_email, phone, "
            "status, subtotal_cents, discount_cents, total_cents, hold_expires_at, notes) "
            f"VALUES ('{A['tenant']}', '{calendar}', '{name}', '{email}', {ph}, 'pending', {cents}, 0, "
            f"{cents}, now() + interval '2 days', 'probe {HARNESS}') RETURNING id")

    def order_state(oid: str) -> tuple:
        rows = db.q("SELECT payment_status, coalesce(contact_id::text,'-'), "
                    f"coalesce(linked_by,'-'), coalesce(linked_evidence,'-'), "
                    f"(linked_at IS NOT NULL)::text FROM booking_orders WHERE id='{oid}'")
        return tuple(rows[0]) if rows else ()

    def purchases_for(contact: str) -> int:
        return db.num(f"SELECT count(*) FROM purchases WHERE contact_id='{contact}'")

    # ── 2. a sale that names one contact by EMAIL is linked at the door ──────────────────────
    o_email = new_order(dana["email"], None, 2500)
    st, body = http("POST", f"{base}/api/booking/orders/{o_email}/mark-paid",
                    {"reference": "probe transfer 1"}, A["token"])
    status, cid, by, evidence, stamped = order_state(o_email)
    check("2 mark-paid linked the sale to the ONE contact its email names",
          st == 200 and cid == dana["id"] and by == "email" and stamped == "true",
          f"HTTP {st} order_email={dana['email']} <-> contact_email={dana['email']} contact={cid[:8]} linked_by={by}")
    check("2b the evidence pair and the time are recorded on the row",
          evidence == dana["email"].lower(),
          f"linked_evidence={evidence} linked_at_present={stamped}")
    check("2c the sale reached the ledger, so lifetime value counts it",
          purchases_for(dana["id"]) == 1,
          f"purchases for Dana = {purchases_for(dana['id'])} (source booking)")
    check("2d the order's payment is recorded as paid", status == "paid",
          f"payment_status={status}")

    # ── 3. AMBIGUOUS (two contacts share the phone) stays unlinked ───────────────────────────
    o_ambig = new_order(f"unmatched-{stamp}@probe.local", SHARED_PHONE, 1000)
    st, body = http("POST", f"{base}/api/booking/orders/{o_ambig}/mark-paid",
                    {"reference": "probe transfer 2"}, A["token"])
    status, cid, by, _, _ = order_state(o_ambig)
    check("3 a phone that matches TWO contacts is refused, not guessed",
          st == 422 and "matches 2 contacts" in msg(body),
          f"HTTP {st} {msg(body)[:170]}")
    check("3b nothing was written: still unpaid, still unlinked, no purchase on either candidate",
          status == "unpaid" and cid == "-" and purchases_for(eve["id"]) == 0
          and purchases_for(frank["id"]) == 0,
          f"payment_status={status} contact={cid}")

    # ── 4. a harness address is never link evidence ─────────────────────────────────────────
    # The phone matches exactly ONE contact (Gina). A naive rule would link it; the reserved-address
    # arm must win, or a probe booking lands on a real customer's lifetime number.
    o_harness = new_order(f"held-proof-{stamp}@example.invalid", gina["phone"], 4200,
                          name="Mapping Check")
    st, body = http("POST", f"{base}/api/booking/orders/{o_harness}/mark-paid", {}, A["token"])
    status, cid, by, _, _ = order_state(o_harness)
    check("4 a test address is refused in words and never linked, though its phone names one contact",
          st == 422 and "test address" in msg(body) and cid == "-" and status == "unpaid"
          and purchases_for(gina["id"]) == 0,
          f"HTTP {st} {msg(body)[:110]} · contact={cid} purchases(Gina)={purchases_for(gina['id'])}")

    # ── 5. asked in the same step: the operator names the person ────────────────────────────
    o_pick = new_order(f"unknown-{stamp}@probe.local", None, 9900)
    st, body = http("POST", f"{base}/api/booking/orders/{o_pick}/mark-paid",
                    {"reference": "cash", "contact_id": chosen["id"]}, A["token"])
    status, cid, by, evidence, _ = order_state(o_pick)
    check("5 a sale that names nobody is marked paid by choosing the contact in the same request",
          st == 200 and cid == chosen["id"] and by == "operator" and status == "paid",
          f"HTTP {st} contact={cid[:8]} linked_by={by}")
    check("5b the purchase is recorded against the person the operator chose",
          purchases_for(chosen["id"]) == 1, f"purchases for Hal = {purchases_for(chosen['id'])}")

    o_foreign = new_order(f"unknown2-{stamp}@probe.local", None, 500)
    st, body = http("POST", f"{base}/api/booking/orders/{o_foreign}/mark-paid",
                    {"contact_id": other["id"]}, A["token"])
    status, cid, _, _, _ = order_state(o_foreign)
    check("5c a contact belonging to ANOTHER workspace is refused, and nothing is recorded",
          st == 422 and "not on this account" in msg(body) and status == "unpaid" and cid == "-",
          f"HTTP {st} {msg(body)[:110]}")

    # ── 6. the won-deal door ────────────────────────────────────────────────────────────────
    pipeline = db.one("INSERT INTO pipelines (tenant_id, name) "
                      f"VALUES ('{A['tenant']}', 'Probe pipeline {stamp}') RETURNING id")
    open_stage = db.one("INSERT INTO pipeline_stages (pipeline_id, name, position) "
                        f"VALUES ('{pipeline}', 'Qualified', 0) RETURNING id")
    won_stage = db.one("INSERT INTO pipeline_stages (pipeline_id, name, position, probability, is_won) "
                       f"VALUES ('{pipeline}', 'Won', 1, 100, true) RETURNING id")

    def new_deal(name: str, contact: str | None, value: float) -> str:
        cid = "NULL" if contact is None else f"'{contact}'"
        return db.one(
            "INSERT INTO opportunities (tenant_id, pipeline_id, stage_id, contact_id, name, value, currency) "
            f"VALUES ('{A['tenant']}', '{pipeline}', '{open_stage}', {cid}, '{name}', {value}, 'USD') RETURNING id")

    deal_orphan = new_deal(f"Probe orphan quote {stamp}", None, 4400.00)
    st, body = http("PATCH", f"{base}/api/pipelines/{pipeline}/stages/{won_stage}/move/{deal_orphan}",
                    {}, A["token"])
    is_won = db.one(f"SELECT is_won::text FROM opportunities WHERE id='{deal_orphan}'")
    check("6 closing a deal that names nobody is refused in words, and the deal does not move",
          st == 422 and "has no contact attached" in msg(body) and "Attach the person" in msg(body)
          and is_won == "false",
          f"HTTP {st} {msg(body)[:150]} is_won={is_won}")

    deal_named = new_deal(f"Probe named quote {stamp}", dana["id"], 2200.00)
    st, body = http("PATCH", f"{base}/api/pipelines/{pipeline}/stages/{won_stage}/move/{deal_named}",
                    {}, A["token"])
    is_won = db.one(f"SELECT is_won::text FROM opportunities WHERE id='{deal_named}'")
    check("6b the same move with a contact on the deal closes it and feeds the ledger",
          st == 200 and is_won == "true" and purchases_for(dana["id"]) == 2,
          f"HTTP {st} is_won={is_won} purchases(Dana)={purchases_for(dana['id'])}")

    # 6c/6d — the OTHER two won-deal doors (the API/agent writer, and "Mark won" on the deals screen).
    # Same rule, same sentence: a caller must not be able to find a door where a sale with nobody on it
    # is still allowed.
    deal_w = new_deal(f"Probe writer quote {stamp}", None, 1500.00)
    st, body = http("POST", f"{base}/api/deals/{deal_w}/status", {"status": "won"}, A["token"])
    is_won = db.one(f"SELECT is_won::text FROM opportunities WHERE id='{deal_w}'")
    check("6c the deals writer (status door) refuses a win that names nobody",
          st == 422 and "has no contact attached" in msg(body) and is_won == "false",
          f"HTTP {st} {msg(body)[:110]} is_won={is_won}")
    deal_wn = new_deal(f"Probe writer named quote {stamp}", chosen["id"], 800.00)
    st, body = http("POST", f"{base}/api/deals/{deal_wn}/status", {"status": "won"}, A["token"])
    is_won = db.one(f"SELECT is_won::text FROM opportunities WHERE id='{deal_wn}'")
    deal_purchase = db.num(f"SELECT count(*) FROM purchases WHERE tenant_id='{A['tenant']}' "
                          f"AND source='deal' AND contact_id='{chosen['id']}'")
    check("6d a win through that door with a contact on it closes AND reaches the ledger",
          st == 200 and is_won == "true" and deal_purchase == 1,
          f"HTTP {st} is_won={is_won} purchases(source=deal, Hal)={deal_purchase}")

    # ── 7. the figure discloses the gap ────────────────────────────────────────────────────
    st, ltv_clean = http("GET", f"{base}/api/contacts/{dana['id']}/lifetime-value", token=A["token"])
    check("7 a clean account's figure carries NO caption and no unlinked sale",
          st == 200 and ltv_clean.get("unlinked_sales_caption") is None
          and ltv_clean["unlinked_sales"]["total"] == 0,
          f"HTTP {st} total_cents={ltv_clean.get('total_cents')} unlinked={ltv_clean.get('unlinked_sales')}")

    # A paid sale recorded without a contact is exactly what the old doors produced. Seed one the way
    # history did, then read the figure's OWN caption.
    orphan_paid = new_order(f"legacy-{stamp}@probe.local", None, 3300, name="Legacy Buyer")
    db.q(f"UPDATE booking_orders SET payment_status='paid', paid_at=now() WHERE id='{orphan_paid}'")
    st, ltv_gap = http("GET", f"{base}/api/contacts/{dana['id']}/lifetime-value", token=A["token"])
    cap = ltv_gap.get("unlinked_sales_caption") or ""
    check("7b the caption appears the moment a paid sale recorded without a contact exists",
          st == 200 and ltv_gap["unlinked_sales"]["booking_orders"] == 1
          and "1 sale recorded without a contact" in cap and "not counted in this figure" in cap,
          f"HTTP {st} caption={cap[:180]}")
    check("7c the figure itself does not move — the sale was never counted, and now it says so",
          ltv_gap.get("total_cents") == ltv_clean.get("total_cents"),
          f"total before={ltv_clean.get('total_cents')} after={ltv_gap.get('total_cents')}")
    check("7d orders that name nobody at all are counted for the operator",
          ltv_gap.get("orders_without_contact", 0) >= 3,
          f"orders_without_contact={ltv_gap.get('orders_without_contact')}")
    db.q(f"DELETE FROM booking_orders WHERE id='{orphan_paid}'")
    st, ltv_after = http("GET", f"{base}/api/contacts/{dana['id']}/lifetime-value", token=A["token"])
    check("7e the caption goes away when the unlinked sale does",
          ltv_after.get("unlinked_sales_caption") is None,
          f"caption={ltv_after.get('unlinked_sales_caption')}")

    # ── 8. tenancy ──────────────────────────────────────────────────────────────────────────
    st, ltv_b = http("GET", f"{base}/api/contacts/{other['id']}/lifetime-value", token=B["token"])
    check("8 the other workspace's figure discloses only its own rows",
          st == 200 and ltv_b["unlinked_sales"]["total"] == 0,
          f"HTTP {st} B unlinked={ltv_b.get('unlinked_sales')}")
    st, _ = http("GET", f"{base}/api/contacts/{dana['id']}/lifetime-value", token=B["token"])
    check("8b the other workspace cannot read this contact's figure (404)", st == 404, f"HTTP {st}")

    # ── 9. the migration's own backfill, on probe rows, rolled back ─────────────────────────
    back_email = f"linkback-{stamp}@probe.local"
    st, resp = http("POST", f"{base}/api/contacts",
                    {"first_name": "Backfill", "last_name": "Buyer", "email": back_email}, A["token"])
    back_contact = (resp or {}).get("id") if isinstance(resp, dict) else None
    o_back = new_order(back_email, None, 1700, name="Backfill Buyer")
    o_back_ambig = new_order(f"backfill-none-{stamp}@probe.local", SHARED_PHONE, 1800)
    migration_sql = open(MIGRATION, encoding="utf-8").read()
    out = db.script(
        "BEGIN;\n" + migration_sql + "\n"
        f"SELECT 'backfill', id::text, coalesce(contact_id::text,'-'), coalesce(linked_by,'-') "
        f"FROM booking_orders WHERE id IN ('{o_back}','{o_back_ambig}');\n"
        "ROLLBACK;\n")
    rows = [l.split("|") for l in out.splitlines() if l.startswith("backfill")]
    linked = {r[1]: (r[2], r[3]) for r in rows}
    check("9 the migration's own backfill links the exact-match order inside a rolled-back transaction",
          back_contact is not None
          and linked.get(o_back, ("-", "-"))[0] == back_contact
          and linked.get(o_back, ("-", "-"))[1] == "email",
          f"order={o_back[:8]} -> contact={(back_contact or '?')[:8]} by={linked.get(o_back, ('?', '?'))[1]}")
    check("9b the ambiguous order is left alone by the backfill (its phone matches two contacts)",
          linked.get(o_back_ambig, ("-", "-"))[0] == "-",
          f"contact={linked.get(o_back_ambig, ('?', '?'))[0]}")

    # ── 10. census after, and nothing on live was touched ──────────────────────────────────
    after = census()
    note(f"CENSUS after:  {after}")
    probe_array = "ARRAY[" + ",".join(f"'{t}'::uuid" for t in tenants) + "]"
    unlinked_live_after = db.num(
        f"SELECT count(*) FROM booking_orders WHERE contact_id IS NULL AND tenant_id <> ALL({probe_array})")
    check("10 no pre-existing live row was silently relinked",
          unlinked_live_after == unlinked_live_before,
          f"unlinked live orders before={unlinked_live_before} after={unlinked_live_after}")

    print(f"\n== {len(PASS)} passed, {len(FAIL)} failed")
    if FAIL:
        print("FAILED: " + "; ".join(FAIL))

    if not args.keep:
        for tid in tenants:
            db.q(f"DELETE FROM purchases WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM opportunities WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM pipeline_stages WHERE pipeline_id IN "
                 f"(SELECT id FROM pipelines WHERE tenant_id='{tid}')")
            db.q(f"DELETE FROM pipelines WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM booking_bookings WHERE order_id IN "
                 f"(SELECT id FROM booking_orders WHERE tenant_id='{tid}')")
            db.q(f"DELETE FROM booking_orders WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM booking_resources WHERE calendar_id IN "
                 f"(SELECT id FROM booking_calendars WHERE tenant_id='{tid}')")
            db.q(f"DELETE FROM booking_calendars WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM contacts WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM users WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM tenants WHERE id='{tid}'")
        left = db.num("SELECT count(*) FROM tenants WHERE id IN ("
                      + ",".join(f"'{t}'::uuid" for t in tenants) + ")")
        residue_rows = db.num(f"SELECT count(*) FROM booking_orders WHERE tenant_id IN ("
                              + ",".join(f"'{t}'::uuid" for t in tenants) + ")")
        print(f"residue: probe tenants left = {left} · probe orders left = {residue_rows}")

    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
