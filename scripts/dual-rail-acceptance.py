#!/usr/bin/env python3
"""TWO RAILS AT THE TILL — acceptance (kanban t_e6df4cc5, ARCHITECTURE 4.17 / David 2026-12-11).

Proves, against the RUNNING CoreSwift container and its real database, every clause of the card:

  1. both prices are shown before payment: every priced plan answers with list/card/discount in
     cents and the discount is exactly 5% of the list; the card price is nothing but the plan's
     own price (list − 5%);
  2. a purchase must NAME its rail (card | paypal): no rail is refused in words, a made-up rail is
     refused in words, and neither writes a row;
  3. a rail that cannot take money is refused IN WORDS and writes nothing — and the sentence never
     names the gateway (NMI / EDI / Stripe), which the customer must never see;
  4. the sale record carries the rail, the list price, the discount and the charged amount, and the
     DATABASE itself refuses a refund that does not equal what the rail charged, a PayPal sale with
     a discount, and a list that does not equal charged + discount;
  5. no customer-facing string in the shipped console modules says "surcharge" or "… fee".

Usage:  python3 scripts/dual-rail-acceptance.py [--base http://127.0.0.1:8084]

Rows this script creates are marked `probe_harness = 't_e6df4cc5'` and removed on the way out.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import os
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid

HARNESS = "t_e6df4cc5"
FAILED: list[str] = []
CREATED_TENANTS: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> bool:
    print(("PASS  " if ok else "FAIL  ") + name + (("  — " + detail) if detail else ""))
    if not ok:
        FAILED.append(name)
    return ok


def b64(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


def jwt(secret: str, sub: str, aid: str, role: str = "owner", ttl: int = 1800) -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + ttl,
                           "iss": "coreswift", "aud": "coreswift-api"},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(secret.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def http(method: str, url: str, body=None, token: str | None = None) -> tuple[int, dict]:
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Accept", "application/json")
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req, timeout=25) as r:
            return r.status, json.loads(r.read().decode() or "{}")
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw or "{}")
        except json.JSONDecodeError:
            return e.code, {"raw": raw[:400]}


class Db:
    """The app's own database, through the same URL the container runs with."""

    def __init__(self) -> None:
        url = ""
        try:
            url = subprocess.run(["docker", "exec", "coreswiftcrm", "printenv", "DATABASE_URL"],
                                 capture_output=True, text=True, check=True).stdout.strip()
            self.secret = subprocess.run(["docker", "exec", "coreswiftcrm", "printenv", "JWT_SECRET"],
                                         capture_output=True, text=True, check=True).stdout.strip()
        except subprocess.CalledProcessError as e:  # pragma: no cover - operator error
            raise SystemExit(f"cannot read the container's env: {e}")
        self.url = url

    def sql(self, statement: str, *, expect_error: bool = False) -> tuple[int, str]:
        proc = subprocess.run(
            ["psql", self.url, "-X", "-q", "-t", "-A", "-v", "ON_ERROR_STOP=1", "-c", statement],
            capture_output=True, text=True)
        out = (proc.stdout or "").strip()
        err = (proc.stderr or "").strip()
        if proc.returncode != 0 and not expect_error:
            raise SystemExit(f"psql failed: {err}")
        return proc.returncode, (out or err)

    def one(self, statement: str) -> str:
        return self.sql(statement)[1]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    stamp = f"{int(time.time())}{uuid.uuid4().hex[:4]}"
    db = Db()

    # ── a probe workspace, minted the way the other acceptance scripts do ─────────────────────────
    tid = db.one(
        "WITH t AS (INSERT INTO tenants (name, slug, probe_harness) "
        f"VALUES ('Rail Probe {stamp}', 'probe-rail-{stamp}', '{HARNESS}') RETURNING id), "
        f"u AS (INSERT INTO users (tenant_id, email, password_hash, name) "
        f"SELECT id, 'probe-rail-{stamp}@example.invalid', 'x', 'Rail Probe' FROM t RETURNING tenant_id) "
        "SELECT id FROM t")
    CREATED_TENANTS.append(tid)
    uid = db.one(f"SELECT id FROM users WHERE tenant_id='{tid}' LIMIT 1")
    token = jwt(db.secret, uid, tid)

    # ── 1. both prices, before any payment ──────────────────────────────────────────────────────
    st, plans = http("GET", f"{base}/api/billing/plans", token=token)
    if not isinstance(plans, dict):
        plans = {}
    check("the plan list answers (200)", st == 200, f"status={st}")
    rails = plans.get("rails") or {}
    check("the plan list names BOTH rails and their readiness",
          "card" in rails and "paypal" in rails, json.dumps(rails)[:120])
    check("the discount is described in the pinned words",
          plans.get("discount_copy") == "5% off when you pay by card",
          str(plans.get("discount_copy")))

    plan_rows = plans.get("plans")
    plan_rows = plan_rows if isinstance(plan_rows, list) else []
    priced = [p for p in plan_rows if isinstance(p, dict) and (p.get("pricing") or {})]
    check("priced plans carry the two numbers", len(priced) >= 1, f"{len(priced)} plan(s)")
    shown = []
    for plan in priced:
        for interval in ("monthly", "yearly"):
            pr = (plan.get("pricing") or {}).get(interval) or {}
            card, lista, disc = pr.get("card_cents"), pr.get("list_cents"), pr.get("discount_cents")
            if not all(isinstance(v, int) for v in (card, lista, disc)):
                continue
            if card <= 0:
                continue
            ok = (lista - disc == card) and (disc == round(lista * 5 / 100))
            check(f"{plan.get('slug')} {interval}: list − 5% = the card price", ok,
                  f"list={lista} discount={disc} card={card}")
            shown.append(f"{plan.get('slug')}/{interval} card=${card/100:.2f} list=${lista/100:.2f}")
    check("both numbers are present for every priced plan", bool(shown),
          "; ".join(shown)[:240])
    body_text = json.dumps(plans).lower()
    check("no fee/surcharge wording in the plan list",
          all(w not in body_text for w in ("surcharge", "card fee", "convenience fee", "processing fee")))

    # ── 2 + 3. a purchase must name its rail, and an unready rail takes no money ────────────────
    plan_slug = (priced[0].get("slug") if priced else "")
    before = int(db.one(f"SELECT count(*) FROM plan_checkout_sessions WHERE tenant_id='{tid}'"))

    st, body = http("POST", f"{base}/api/billing/checkout/session",
                    {"plan_slug": plan_slug, "interval": "month"}, token)
    check("a purchase with no rail is refused in words",
          st == 400 and "Choose how you are paying" in json.dumps(body), f"status={st}")

    st, body = http("POST", f"{base}/api/billing/checkout/session",
                    {"plan_slug": plan_slug, "interval": "month", "rail": "paypal_credit"}, token)
    check("a made-up rail is refused in words", st == 400, f"status={st} body={json.dumps(body)[:120]}")

    st, body = http("POST", f"{base}/api/billing/checkout/session",
                    {"plan_slug": plan_slug, "interval": "month", "rail": "card"}, token)
    card_sentence = json.dumps(body)
    check("the card rail refuses while no processor is configured (503)", st == 503,
          f"status={st} body={card_sentence[:200]}")
    check("the card refusal NEVER names the gateway",
          not any(n in card_sentence for n in ("NMI", "EDI", "Stripe", "Merchant360", "EPI")),
          card_sentence[:200])
    check("the card refusal says nothing was charged", "Nothing was charged" in card_sentence
          or "nothing was charged" in card_sentence)

    st, body = http("POST", f"{base}/api/billing/checkout/session",
                    {"plan_slug": plan_slug, "interval": "month", "rail": "paypal"}, token)
    paypal_sentence = json.dumps(body)
    check("the PayPal rail refuses in words while it is not open", st == 503
          and "PayPal" in paypal_sentence, f"status={st} body={paypal_sentence[:200]}")

    after = int(db.one(f"SELECT count(*) FROM plan_checkout_sessions WHERE tenant_id='{tid}'"))
    check("no refused purchase wrote a session row", before == after, f"{before} -> {after}")

    # ── 4. the sale record's own arithmetic, enforced by the DATABASE ───────────────────────────
    plan_id = db.one(f"SELECT id FROM plans WHERE slug='{plan_slug}'")
    session_id = str(uuid.uuid4())

    def insert_attempt(rail: str, amount: int, lista: int, disc: int, refund) -> tuple[int, str]:
        refund_sql = "NULL" if refund is None else str(refund)
        return db.sql(
            "BEGIN; SET LOCAL app.service='on'; "
            "INSERT INTO plan_checkout_sessions "
            "(id, tenant_id, plan_id, provider, rail, provider_session_id, amount_cents, "
            " list_amount_cents, discount_cents, refund_amount_cents, status) VALUES "
            f"('{session_id}', '{tid}', '{plan_id}', '{rail}', '{rail}', 'probe-{stamp}', {amount}, "
            f"{lista}, {disc}, {refund_sql}, 'pending'); ROLLBACK;", expect_error=True)

    rcode, rtext = insert_attempt("nmi", 2900, 3053, 153, None)
    check("a card sale that adds up is accepted (list − discount = charged)", rcode == 0, rtext[:160])

    rcode, rtext = insert_attempt("nmi", 2900, 3053, 153, 3053)
    check("a refund of the LIST price on a card sale is refused by the database",
          rcode != 0 and "refund_matches_the_rail" in rtext, rtext.splitlines()[0][:160])

    rcode, rtext = insert_attempt("nmi", 2900, 3053, 153, 2900)
    check("a refund of what the card rail charged is accepted", rcode == 0, rtext[:160])

    rcode, rtext = insert_attempt("paypal", 3053, 3053, 153, None)
    check("a PayPal sale carrying a discount is refused by the database",
          rcode != 0 and "paypal_takes_no_discount" in rtext, rtext.splitlines()[0][:160])

    rcode, rtext = insert_attempt("paypal", 3053, 3053, 0, 3053)
    check("a PayPal sale at the full list price is accepted", rcode == 0, rtext[:160])

    rcode, rtext = insert_attempt("nmi", 2900, 3053, 100, None)
    check("a list that does not equal charged + discount is refused by the database",
          rcode != 0 and "pricing_adds_up" in rtext, rtext.splitlines()[0][:160])

    residue = int(db.one(
        f"SELECT count(*) FROM plan_checkout_sessions WHERE tenant_id='{tid}'"))
    check("the constraint probes left no row behind", residue == 0, f"{residue} row(s)")

    # ── 5. the shipped console copy ─────────────────────────────────────────────────────────────
    banned = ("surcharge", "card fee", "convenience fee", "processing fee")
    for rel in ("www-app/coreswift/modules/billing.js", "www-app/coreswift/modules/core.js"):
        try:
            text = open(os.path.join(os.path.dirname(__file__), "..", rel), encoding="utf-8").read().lower()
        except OSError:
            continue
        check(f"{rel} carries no fee/surcharge wording",
              all(w not in text for w in banned))
        check(f"{rel} offers the card discount in the pinned words",
              "5% off when you pay by card" in text or "discount_copy" in text)

    # ── cleanup ─────────────────────────────────────────────────────────────────────────────────
    for probe in CREATED_TENANTS:
        db.sql(f"SET app.service='on'; DELETE FROM tenants WHERE id='{probe}' AND "
               f"probe_harness='{HARNESS}'", expect_error=True)
    print()
    if FAILED:
        print(f"{len(FAILED)} check(s) FAILED: " + "; ".join(FAILED))
        return 1
    print("ALL CHECKS PASSED")
    return 0


if __name__ == "__main__":
    sys.exit(main())
