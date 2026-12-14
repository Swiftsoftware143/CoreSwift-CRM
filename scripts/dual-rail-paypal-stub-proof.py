#!/usr/bin/env python3
"""PAYPAL RAIL, PROVED LIVE WITH A STUB PROVIDER (kanban t_e6df4cc5).

No PayPal credential exists on this install, so the rail cannot be driven against PayPal itself. The
app's adapter honours `provider_keys.base_url` (the seam its own proof harness uses), so this script
puts a PayPal-shaped STUB on the docker bridge, points a throwaway PayPal slot at it, and drives the
REAL app: real routes, real pricing, real sale record, real webhook verification call.

Legs, in order:
  1. the stub accepts the OAuth token exchange (PayPal's shape: POST /v1/oauth2/token, basic auth);
  2. `POST /api/billing/checkout/session {rail: paypal}` creates a PayPal ORDER for the LIST price and
     answers the approve page — the session row records rail=paypal, list=charged, discount=0;
  3. the browser return hop `GET /api/payment-webhooks/paypal-return` CAPTURES the order server-side,
     the stub sees the capture, the row keeps status `pending` (a return URL never seats a plan);
  4. the same rail's CARD twin is still refused in words (no processor), so the two rails really are
     switch-gated independently;
  5. a PayPal `PAYMENT.CAPTURE.COMPLETED` delivery is verified THROUGH the stub's
     `verify-webhook-signature` and only then seats the plan — at the list price, for a buyer who paid
     the list price;
  6. residue: the probe workspace and the throwaway slot are deleted, and the install's provider rows
     are back to the baseline this run measured.

Usage: python3 scripts/dual-rail-paypal-stub-proof.py [--base http://127.0.0.1:8084]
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
import threading
import time
import urllib.error
import urllib.request
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

TAG = "t_e6df4cc5"
HARNESS = "t_e6df4cc5"
STUB_PORT = 8199
ORDER_ID = "ORDER-PROBE-" + uuid.uuid4().hex[:10].upper()
CAPTURE_ID = "CAPTURE-PROBE-" + uuid.uuid4().hex[:10].upper()
CALLS: list[tuple[str, str, dict]] = []
FAILED: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> bool:
    print(("PASS  " if ok else "FAIL  ") + name + (("  — " + detail) if detail else ""))
    if not ok:
        FAILED.append(name)
    return ok


def b64(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


def env_of_container(name: str) -> str:
    return subprocess.run(["docker", "exec", "coreswiftcrm", "printenv", name],
                          capture_output=True, text=True, check=True).stdout.strip()


DB = env_of_container("DATABASE_URL")
JWT_SECRET = env_of_container("JWT_SECRET")
SRV_SECRET = env_of_container("CORESWIFT_SECRET")


def psql(sql: str, expect_error: bool = False) -> str:
    # The app's tables are behind RLS: a bare psql session sees ZERO rows and every read/write of a
    # row it does not own silently matches nothing. The container runs with `app.service=on` (its
    # own service role), so this harness must too — set once per session in PGOPTIONS so it never
    # pollutes the `-tA` output the callers parse.
    env = dict(os.environ, PGOPTIONS="-c app.service=on")
    r = subprocess.run(["psql", DB, "-X", "-q", "-tAF|", "-v", "ON_ERROR_STOP=1", "-c", sql],
                       capture_output=True, text=True, env=env)
    if r.returncode != 0:
        if expect_error:
            return "ERROR: " + (r.stderr or "").strip()
        raise SystemExit(f"psql failed: {r.stderr.strip()}")
    return r.stdout.strip()


def mint(sub: str, aid: str, role: str = "owner") -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + 3600,
                           "iss": "coreswift", "aud": "coreswift-api"},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(JWT_SECRET.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def seal(tenant_id: str, plaintext: str) -> str:
    """The app's own at-rest seal: sha256(CORESWIFT_SECRET ':' tenant_uuid_bytes) -> AES-256-GCM."""
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM
    key = hashlib.sha256(SRV_SECRET.encode() + b":" + uuid.UUID(tenant_id).bytes).digest()
    nonce = os.urandom(12)
    ct = AESGCM(key).encrypt(nonce, plaintext.encode(), None)
    return "enc:v1:" + base64.b64encode(nonce + ct).decode()


def call(method: str, path: str, token: str | None = None, payload=None,
         base: str = "http://127.0.0.1:8084"):
    data = json.dumps(payload).encode() if payload is not None else None
    req = urllib.request.Request(base.rstrip("/") + path, data=data, method=method)
    req.add_header("Accept", "application/json")
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")

    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k):  # noqa: D401 - a redirect is the ANSWER here
            return None

    opener = urllib.request.build_opener(NoRedirect() if method == "GET" else urllib.request.HTTPHandler)
    try:
        with opener.open(req, timeout=25) as r:
            raw = r.read().decode()
            try:
                return r.status, json.loads(raw or "{}"), dict(r.headers)
            except json.JSONDecodeError:
                return r.status, {"raw": raw[:300]}, dict(r.headers)
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw or "{}"), dict(e.headers or {})
        except json.JSONDecodeError:
            return e.code, {"raw": raw[:300]}, dict(e.headers or {})


class Stub(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format, *args):  # noqa: A002 - the base class's signature
        pass

    def _json(self, code: int, body: dict) -> None:
        raw = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length).decode() if length else ""
        try:
            body = json.loads(raw) if raw.strip().startswith("{") else {}
        except json.JSONDecodeError:
            body = {}
        CALLS.append(("POST", self.path, body))
        if self.path.startswith("/v1/oauth2/token"):
            return self._json(200, {"access_token": "probe-access-token", "expires_in": 32000})
        if self.path.startswith("/v1/notifications/verify-webhook-signature"):
            return self._json(200, {"verification_status": "SUCCESS"})
        if self.path == "/v2/checkout/orders":
            return self._json(201, {
                "id": ORDER_ID,
                "status": "CREATED",
                "links": [
                    {"rel": "self", "href": f"http://paypal.test/v2/checkout/orders/{ORDER_ID}"},
                    {"rel": "approve", "href": f"http://paypal.test/checkoutnow?token={ORDER_ID}"},
                ],
            })
        if self.path == f"/v2/checkout/orders/{ORDER_ID}/capture":
            return self._json(201, {
                "id": ORDER_ID,
                "status": "COMPLETED",
                "purchase_units": [{
                    "payments": {"captures": [{
                        "id": CAPTURE_ID,
                        "status": "COMPLETED",
                        "amount": {"value": "30.53", "currency_code": "USD"},
                    }]}
                }],
            })
        return self._json(404, {"name": "RESOURCE_NOT_FOUND"})

    def do_GET(self):  # noqa: N802
        CALLS.append(("GET", self.path, {}))
        if self.path == f"/v2/checkout/orders/{ORDER_ID}":
            return self._json(200, {"id": ORDER_ID, "status": "COMPLETED", "purchase_units": [{
                "payments": {"captures": [{"id": CAPTURE_ID, "amount": {"value": "30.53",
                                                                         "currency_code": "USD"}}]}}]})
        return self._json(404, {"name": "RESOURCE_NOT_FOUND"})


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    ap.add_argument("--bridge", default="172.17.0.1")
    args = ap.parse_args()
    base = args.base

    stub = ThreadingHTTPServer(("0.0.0.0", STUB_PORT), Stub)
    threading.Thread(target=stub.serve_forever, daemon=True).start()

    baseline_slots = psql(f"select count(*) from provider_keys where provider='paypal'")
    platform = psql("select id from tenants where slug='swiftsoftware' limit 1")
    if not platform:
        raise SystemExit("no platform tenant (slug swiftsoftware) — this install cannot sell its own plans")

    stamp = uuid.uuid4().hex[:8]
    tid = str(uuid.uuid4())
    uid = str(uuid.uuid4())
    plan_slug = psql("select slug from plans where is_active and price_monthly > 0 "
                     "order by price_monthly limit 1")
    card_cents = int(psql(f"select round(price_monthly*100)::bigint from plans where slug='{plan_slug}'"))
    list_cents = (card_cents * 20 + 9) // 19

    try:
        # ── the throwaway PayPal slot on the PLATFORM workspace (base_url -> the stub) ────────────
        psql(
            "INSERT INTO provider_keys (id, tenant_id, provider, api_key, base_url, metadata, is_active, scope) "
            f"VALUES ('{uuid.uuid4()}', '{platform}', 'paypal', '{seal(platform, 'probe-client:probe-secret')}', "
            f"'http://{args.bridge}:{STUB_PORT}', "
            f"'{{\"webhook_id\":\"probe-webhook-{stamp}\"}}'::jsonb, true, 'tenant') "
            "ON CONFLICT (tenant_id, provider) DO UPDATE SET base_url = EXCLUDED.base_url, "
            "api_key = EXCLUDED.api_key, metadata = EXCLUDED.metadata, is_active = true")

        # ── a probe buyer ─────────────────────────────────────────────────────────────────────────
        psql("SET app.service='on'; INSERT INTO tenants (id, name, slug, probe_harness) VALUES "
             f"('{tid}', 'Rail Paypal {stamp}', 'probe-rail-pp-{stamp}', '{HARNESS}')")
        psql("SET app.service='on'; INSERT INTO users (id, tenant_id, email, password_hash, name) VALUES "
             f"('{uid}', '{tid}', 'probe-rail-pp-{stamp}@example.invalid', 'x', 'Rail Paypal')")
        token = mint(uid, tid)

        # ── 1. the till now offers PayPal, because a credential exists ───────────────────────────
        st, plans, _ = call("GET", "/api/billing/plans", token, base=base)
        rails = (plans or {}).get("rails") or {}
        check("the plan list reports the PayPal rail as OPEN once it is configured",
              st == 200 and bool((rails.get("paypal") or {}).get("available")),
              json.dumps(rails)[:160])

        # ── 2. the ORDER is created at the LIST price ────────────────────────────────────────────
        st, body, _ = call("POST", "/api/billing/checkout/session",
                           token, {"plan_slug": plan_slug, "interval": "month", "rail": "paypal"},
                           base=base)
        check("PayPal checkout is accepted (200)", st == 200, f"status={st} body={json.dumps(body)[:200]}")
        check("PayPal charges the LIST price",
              body.get("amount_cents") == list_cents and body.get("list_cents") == list_cents,
              f"amount={body.get('amount_cents')} list={body.get('list_cents')} (card={card_cents})")
        check("a PayPal sale carries NO discount", body.get("discount_cents") == 0,
              str(body.get("discount_cents")))
        check("the sale record says rail=paypal", body.get("rail") == "paypal")
        check("the buyer is sent to the provider's approve page",
              bool(isinstance(body.get("url"), str) and "checkoutnow" in body["url"]),
              str(body.get("url")))

        order_call = next((c for c in CALLS if c[1] == "/v2/checkout/orders"), None)
        check("the app really created a PayPal order at the stub", order_call is not None)
        if order_call:
            amount = (order_call[2].get("purchase_units") or [{}])[0].get("amount", {})
            check("the order amount is the list price, in dollars",
                  amount.get("value") == f"{list_cents // 100}.{list_cents % 100:02d}",
                  json.dumps(amount))
            check("the order names the app's own row (reference_id)",
                  bool((order_call[2].get("purchase_units") or [{}])[0].get("reference_id")))

        sid = psql(f"select id from plan_checkout_sessions where tenant_id='{tid}' "
                   f"and provider='paypal' order by created_at desc limit 1")
        row = psql(f"select rail||'|'||amount_cents||'|'||list_amount_cents||'|'||discount_cents||'|'||status "
                   f"from plan_checkout_sessions where id='{sid}'")
        check("the session row stores rail|charged|list|discount|status = paypal|list|list|0|pending",
              row == f"paypal|{list_cents}|{list_cents}|0|pending", row)

        # ── 3. the return hop CAPTURES the money, and seats nothing ─────────────────────────────
        st, _, headers = call("GET", f"/api/payment-webhooks/paypal-return?s={sid}&token={ORDER_ID}",
                              base=base)
        location = next((v for k, v in (headers or {}).items() if k.lower() == "location"), "")
        check("the return hop redirects the buyer back to the app",
              bool(st in (302, 303, 307) and location), f"status={st} location={location[:120]}")
        check("the return hop reports the PayPal rail", "rail=paypal" in location, location[:120])
        check("the app captured the approved order at the stub",
              any(c[1] == f"/v2/checkout/orders/{ORDER_ID}/capture" for c in CALLS))
        txn = psql(f"select coalesce(provider_transaction_id,'') from plan_checkout_sessions where id='{sid}'")
        check("the capture id is recorded on the sale", txn == CAPTURE_ID, txn)
        check("the return hop seated NO plan (the webhook does that)",
              psql(f"select count(*) from tenant_plans where tenant_id='{tid}'") == "0")

        # ── 4. the card rail is still refused in words (independent switch) ─────────────────────
        st, card_body, _ = call("POST", "/api/billing/checkout/session",
                                token, {"plan_slug": plan_slug, "interval": "month", "rail": "card"},
                                base=base)
        check("the card rail is refused in words while it has no processor", st == 503,
              f"status={st} body={json.dumps(card_body)[:160]}")

        # ── 5. the VERIFIED delivery seats the plan at the list price ───────────────────────────
        event_id = "WH-PROBE-" + uuid.uuid4().hex[:10].upper()
        delivery = {
            "id": event_id,
            "event_type": "PAYMENT.CAPTURE.COMPLETED",
            "resource": {
                "id": CAPTURE_ID,
                "status": "COMPLETED",
                "amount": {"value": f"{list_cents // 100}.{list_cents % 100:02d}",
                           "currency_code": "USD"},
                "supplementary_data": {"related_ids": {"order_id": ORDER_ID}},
            },
        }
        raw = json.dumps(delivery).encode()
        req = urllib.request.Request(base.rstrip("/") + "/api/payment-webhooks/paypal", data=raw,
                                     method="POST")
        for header, value in (
            ("paypal-transmission-id", str(uuid.uuid4())),
            ("paypal-transmission-time", time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())),
            ("paypal-cert-url", "https://api.paypal.com/cert.pem"),
            ("paypal-auth-algo", "SHA256withRSA"),
            ("paypal-transmission-sig", "probe-signature"),
        ):
            req.add_header(header, value)
        req.add_header("Content-Type", "application/json")
        with urllib.request.urlopen(req, timeout=25) as r:
            answer = json.loads(r.read().decode() or "{}")
        check("the delivery was verified by asking the provider (stub) and accepted",
              answer.get("fulfilment") == "plan_activated", json.dumps(answer)[:200])
        check("verification really went through the provider's own API",
              any(c[1] == "/v1/notifications/verify-webhook-signature" for c in CALLS))
        seated = psql(f"select p.slug from tenant_plans tp join plans p on p.id=tp.plan_id "
                      f"where tp.tenant_id='{tid}'")
        check("the buyer's plan was seated by the verified webhook", seated == plan_slug, seated)
        status = psql(f"select status from plan_checkout_sessions where id='{sid}'")
        check("the sale is marked paid only after the webhook", status == "paid", status)

        # ⚠ the same delivery again must be a replay, not a second seat
        req2 = urllib.request.Request(base.rstrip("/") + "/api/payment-webhooks/paypal", data=raw,
                                      method="POST")
        for header, value in (
            ("paypal-transmission-id", str(uuid.uuid4())),
            ("paypal-transmission-time", time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())),
            ("paypal-cert-url", "https://api.paypal.com/cert.pem"),
            ("paypal-auth-algo", "SHA256withRSA"),
            ("paypal-transmission-sig", "probe-signature"),
        ):
            req2.add_header(header, value)
        req2.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(req2, timeout=25) as r:
                replay = (r.status, json.loads(r.read().decode() or "{}"))
        except urllib.error.HTTPError as e:
            replay = (e.code, json.loads(e.read().decode() or "{}"))
        check("a replayed delivery is refused as a replay", replay[0] == 409,
              f"status={replay[0]} body={json.dumps(replay[1])[:140]}")
        check("…and it did not seat the plan twice",
              psql(f"select count(*) from tenant_plans where tenant_id='{tid}'") == "1")
    finally:
        psql(f"DELETE FROM plan_checkout_sessions WHERE tenant_id='{tid}'", expect_error=True)
        psql(f"DELETE FROM payment_webhook_events WHERE tenant_id='{tid}'", expect_error=True)
        # THE DELIVERY ROW BELONGS TO THE SELLER, NOT THE BUYER. A verified delivery is recorded
        # against the PLATFORM workspace (that is whose till took the money), so the probe-tenant
        # delete above can never remove it: measured 2026-12-14 (t_85e3eab3) — three `WH-PROBE-…`
        # rows were sitting in payment_webhook_events, one per earlier run. Sweep THIS run's own
        # delivery by its id, so "residue is zero" is true of the events table too.
        probe_event = locals().get("event_id")
        if probe_event:
            psql(f"DELETE FROM payment_webhook_events WHERE event_id='{probe_event}'",
                 expect_error=True)
        # USERS BEFORE THE TENANT: `users.tenant_id` is RESTRICT, so the tenant delete alone fails
        # and leaves the probe workspace behind (its residue assertion below then fails loudly).
        psql(f"SET app.service='on'; DELETE FROM users WHERE tenant_id='{tid}'", expect_error=True)
        psql(f"SET app.service='on'; DELETE FROM tenants WHERE id='{tid}' AND probe_harness='{HARNESS}'",
             expect_error=True)
        psql(f"DELETE FROM provider_keys WHERE tenant_id='{platform}' AND provider='paypal' "
             f"AND base_url='http://{args.bridge}:{STUB_PORT}'", expect_error=True)
        stub.shutdown()

    after_slots = psql(f"select count(*) from provider_keys where provider='paypal'")
    check("residue: the throwaway PayPal slot is gone (install back to baseline)",
          after_slots == baseline_slots, f"{baseline_slots} -> {after_slots}")
    check("residue: the probe workspace is gone",
          psql(f"select count(*) from tenants where id='{tid}'") == "0")
    if locals().get("event_id"):
        check("residue: this run's own webhook delivery is gone",
              psql(f"select count(*) from payment_webhook_events where event_id='{event_id}'") == "0")

    print()
    if FAILED:
        print(f"{len(FAILED)} check(s) FAILED: " + "; ".join(FAILED))
        return 1
    print("ALL CHECKS PASSED — the PayPal rail took a real order, captured it, and was verified by a webhook")
    return 0


if __name__ == "__main__":
    sys.exit(main())
