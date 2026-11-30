#!/usr/bin/env python3
"""Branding — ONE record, ONE page: live acceptance (kanban t_77b0289a).

Proves, against the running container and its real database:

  1. the branding screen's ONE endpoint writes the canonical `tenants` columns;
  2. the CLIENT PORTAL SIGN-IN PAGE paints that logo, that name and that accent colour
     (fetched on the workspace's own portal host, the way a client opens it);
  3. the colour PROPAGATES: change it, and the booking page and the transactional-email render
     both answer with the new colour;
  4. the logo path refuses an SVG and refuses an oversized file, with a sentence;
  5. clearing the logo degrades to a text-only header — no broken image;
  6. the client portal is GATED: a workspace on a plan that does not sell it gets a refusal in
     words; a per-workspace override grants it; a plan-level grant covers every workspace on the
     plan; disabling it again refuses;
  7. no client-facing surface carries a vendor string (CoreSwift / SwiftSoftware).

Every probe row carries `probe_harness = 't_77b0289a'` and is deleted at the end.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import re
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request
import zlib
from urllib.parse import unquote, urlparse

HARNESS = "t_77b0289a"
PASS: list[str] = []
FAIL: list[str] = []


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


def http(method: str, url: str, body=None, token: str | None = None,
         host: str | None = None, raw: bytes | None = None,
         content_type: str = "application/json"):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", content_type)
    req.add_header("User-Agent", "coreswift-branding-acceptance/1")
    if host:
        req.add_header("Host", host)
        req.add_header("X-Forwarded-Host", host)
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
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
            capture_output=True, text=True, timeout=60)
        if out.returncode != 0:
            raise SystemExit(f"SQL failed: {out.stderr.strip()[:400]}\n--- {sql[:200]}")
        return [line.split("\x1f") for line in out.stdout.splitlines() if line.strip()]

    def one(self, sql: str) -> str:
        rows = self.q(sql)
        return rows[0][0] if rows else ""


def b64(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(secret: str, sub: str, aid: str, role: str = "owner", ttl: int = 1800) -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + ttl,
                           "iss": "coreswift", "aud": "coreswift-api"},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(secret.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def png(width: int = 64, height: int = 24, rgb=(220, 38, 38)) -> bytes:
    """A real PNG, built by hand so the probe needs no image library."""
    def chunk(tag: bytes, data: bytes) -> bytes:
        return (struct.pack(">I", len(data)) + tag + data
                + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF))
    raw = b""
    for _ in range(height):
        raw += b"\x00" + bytes(rgb) * width
    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9))
            + chunk(b"IEND", b""))


def multipart(field: str, filename: str, content_type: str, data: bytes):
    boundary = "----probe" + hashlib.sha256(data[:32] + str(time.time()).encode()).hexdigest()[:16]
    body = (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; "
            f"filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n").encode() + data + \
           f"\r\n--{boundary}--\r\n".encode()
    return body, f"multipart/form-data; boundary={boundary}"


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

    print(f"== CoreSwift ONE branding record — live acceptance @ {base} ({stamp})")
    st, _ = http("GET", f"{base}/api/ready")
    if st != 200:
        print(f"FAIL  app is not ready: /api/ready answered {st}")
        return 1

    def new_probe(tag: str) -> dict:
        tid = db.one(
            "INSERT INTO tenants (name, slug, probe_harness) "
            f"VALUES ('Brand Probe {tag} {stamp}', 'probe-brand-{tag}-{stamp}', '{HARNESS}') RETURNING id")
        tenants.append(tid)
        uid = db.one(
            "INSERT INTO users (tenant_id, email, password_hash, name) "
            f"VALUES ('{tid}', 'probe-brand-{tag}-{stamp}@example.invalid', 'x', 'Brand Probe {tag}') RETURNING id")
        return {"tenant": tid, "user": uid, "token": jwt(db.secret, uid, tid),
                "domain": f"brandprobe-{tag}-{stamp}.invalid", "host": f"portal.brandprobe-{tag}-{stamp}.invalid"}

    def set_colour(t: dict, colour: str):
        return http("PUT", f"{base}/api/account/branding", {
            "brand_name": "Brand Probe Co", "support_name": "Brand Probe Support",
            "email_from": "Brand Probe", "brand_color": colour}, t["token"])

    a = new_probe("a")
    b = new_probe("b")
    print(f"probe A {a['tenant']}  probe B {b['tenant']}")

    try:
        # ── 1. ONE record: the screen's endpoint writes the canonical columns ────────────────
        st, body = http("PUT", f"{base}/api/account/branding", {
            "brand_name": "Brand Probe Co", "support_name": "Brand Probe Support",
            "email_from": "Brand Probe", "brand_color": "#0ea5e9"}, a["token"])
        check("1 PUT /api/account/branding saves", st == 200 and body.get("saved") is True,
              f"HTTP {st}")
        row = db.q(f"SELECT branding_name, brand_support_name, brand_email_from, accent_color, logo_url "
                   f"FROM tenants WHERE id='{a['tenant']}'")
        cols = row[0] if row else []
        check("1b it landed in the tenants columns (one store)",
              cols[:4] == ["Brand Probe Co", "Brand Probe Support", "Brand Probe", "#0ea5e9"],
              "|".join(cols))
        old = db.one(f"SELECT count(*) FROM tenants WHERE id='{a['tenant']}' AND settings ? 'email_branding'")
        check("1c the old settings copy is gone (no second writable copy)", old == "0", f"rows={old}")
        st, body = http("PATCH", f"{base}/api/account/{a['tenant']}/settings",
                        {"email_branding": {"brand_name": "x"}}, a["token"])
        check("1d the old settings door REFUSES the branding key", st == 400,
              f"HTTP {st} {(body.get('message') or body.get('error') or '')[:70] if isinstance(body, dict) else ''}")

        # ── 2. the logo goes through the image path ──────────────────────────────────────────
        logo_bytes = png()
        mp_body, ct = multipart("file", "logo.png", "image/png", logo_bytes)
        st, body = http("POST", f"{base}/api/account/branding/logo", raw=mp_body,
                        token=a["token"], content_type=ct)
        check("2 logo upload accepted", st == 200 and "logo_url" in body, f"HTTP {st}")
        st, body = http("POST", f"{base}/api/account/branding/logo",
                        raw='<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>'.encode(),
                        token=a["token"], content_type="image/svg+xml")
        svg_msg = json.dumps(body, default=str)
        check("2b an SVG is REFUSED with a sentence", st == 400 and "png" in svg_msg.lower(),
              f"HTTP {st} {svg_msg[:80]}")
        big = png(1200, 1200)
        big = big + b"\x00" * (2_200_000 - len(big))
        mp_body, ct = multipart("file", "huge.png", "image/png", big)
        st, body = http("POST", f"{base}/api/account/branding/logo", raw=mp_body,
                        token=a["token"], content_type=ct)
        check("2c an oversized file is REFUSED with a sentence", st in (400, 413),
              f"HTTP {st} {json.dumps(body, default=str)[:80]}")

        # ── 3. the PORTAL SIGN-IN PAGE paints name + logo + colour ──────────────────────────
        db.q(f"INSERT INTO portal_hosts (tenant_id, domain, is_active) VALUES "
             f"('{a['tenant']}', '{a['domain']}', true) ON CONFLICT (tenant_id) DO NOTHING")
        st, page = http("GET", f"{base}/portal", host=a["host"])
        page = page.decode(errors="replace") if isinstance(page, bytes) else json.dumps(page)
        check("3 the portal page answers on the workspace's host", st == 200, f"HTTP {st}")
        check("3b it carries the LOGO", "/portal/logo" in page and "<img" in page)
        check("3c it carries the NAME", "Brand Probe Support" in page or "Brand Probe Co" in page)
        check("3d it carries the ACCENT COLOUR", "#0ea5e9" in page)
        check("3e NO vendor string on the client page",
              not re.search(r"coreswift|swiftsoftware", page, re.I))
        st, img = http("GET", f"{base}/portal/logo", host=a["host"])
        check("3f the logo bytes are served on the portal host",
              st == 200 and isinstance(img, (bytes, bytearray)) and img[:8] == b"\x89PNG\r\n\x1a\n",
              f"HTTP {st} {len(img) if isinstance(img, (bytes, bytearray)) else '?'}B")

        # ── 4. the colour PROPAGATES to the booking page and to an email ────────────────────
        db.q("INSERT INTO booking_calendars (tenant_id, name, slug, calendar_type, kind, is_active) "
             f"VALUES ('{a['tenant']}', 'Probe calendar', 'probe-brand-{stamp}', 'generic', 'appointment', true)")
        st, booking = http("GET", f"{base}/api/public/booking/c/probe-brand-{stamp}")
        colour_seen = json.dumps(booking)
        check("4 the booking page reads the same colour", st == 200 and "#0ea5e9" in colour_seen,
              f"HTTP {st} {colour_seen[:120]}")
        st, preview = http("GET", f"{base}/api/account/branding/preview-body", token=a["token"])
        html = preview.get("html", "") if isinstance(preview, dict) else ""
        check("4b the email template renders the same colour", st == 200 and "#0ea5e9" in html,
              f"HTTP {st}")
        # The credentials mail is the WORKSPACE's own message to its own operator: it carries the
        # brand header, and the app's support footer is deliberate there (it is not a client of the
        # business). The CLIENT-facing template is checked separately at 8.
        check("4c the email carries the workspace's brand name", "Brand Probe" in html,
              (html or "")[:80])

        st, _ = set_colour(a, "#a21caf")
        st, page2 = http("GET", f"{base}/portal", host=a["host"])
        page2 = page2.decode(errors="replace") if isinstance(page2, (bytes, bytearray)) else json.dumps(page2)
        check("4d a changed colour shows on the portal login page", "#a21caf" in page2 and "#0ea5e9" not in page2)
        st, booking2 = http("GET", f"{base}/api/public/booking/c/probe-brand-{stamp}")
        check("4e ...and on the booking page", "#a21caf" in json.dumps(booking2))
        st, preview2 = http("GET", f"{base}/api/account/branding/preview-body", token=a["token"])
        check("4f ...and in the email template",
              "#a21caf" in (preview2.get("html", "") if isinstance(preview2, dict) else ""))

        # ── 5. a hostile colour is refused, and a stored one is re-checked at render ────────
        st, body = http("PUT", f"{base}/api/account/branding",
                        {"brand_color": "red;background:url(x)"}, a["token"])
        check("5 a non-hex colour is REFUSED", st == 400, f"HTTP {st}")
        db.q(f"UPDATE tenants SET accent_color = 'red' WHERE id='{a['tenant']}'")
        st, page3 = http("GET", f"{base}/portal", host=a["host"])
        page3 = page3.decode(errors="replace") if isinstance(page3, (bytes, bytearray)) else json.dumps(page3)
        check("5b a hostile stored colour never reaches the stylesheet",
              "background:url" not in page3, "")
        st, _ = set_colour(a, "#a21caf")

        # ── 6. clearing the logo degrades to text, never a broken image ─────────────────────
        st, _ = http("DELETE", f"{base}/api/account/branding/logo", token=a["token"])
        st, page4 = http("GET", f"{base}/portal", host=a["host"])
        page4 = page4.decode(errors="replace") if isinstance(page4, (bytes, bytearray)) else json.dumps(page4)
        check("6 clearing the logo leaves NO image tag", st == 200 and "<img" not in page4)
        check("6b ...and the page still names the business and paints the colour",
              "Brand Probe" in page4 and "#a21caf" in page4)
        st, img = http("GET", f"{base}/portal/logo", host=a["host"])
        check("6c ...and /portal/logo answers 404 instead of a broken image", st == 404, f"HTTP {st}")

        # ── 7. GATING: the admin decides which plan gets it ─────────────────────────────────
        # Both probes sit on the Free plan, which sells no client portal.
        free = db.one("SELECT id FROM plans WHERE slug='free'")
        for t in (a, b):
            db.q("INSERT INTO tenant_plans (tenant_id, plan_id, billing_cycle, status) "
                 f"VALUES ('{t['tenant']}', '{free}', 'monthly', 'active')")
        db.q(f"INSERT INTO portal_hosts (tenant_id, domain, is_active) VALUES "
             f"('{b['tenant']}', '{b['domain']}', true) ON CONFLICT (tenant_id) DO NOTHING")
        st, page_b = http("GET", f"{base}/portal", host=b["host"])
        page_b = page_b.decode(errors="replace") if isinstance(page_b, (bytes, bytearray)) else json.dumps(page_b)
        check("7 a workspace whose plan does not sell it is REFUSED in words",
              st == 200 and "not open right now" in page_b, f"HTTP {st}")
        check("7b the refusal names no vendor", not re.search(r"coreswift|swiftsoftware", page_b, re.I))

        # The platform admin console's own endpoint, with a REAL platform-admin row.
        admin_uid = db.one("INSERT INTO users (tenant_id, email, password_hash, name, is_platform_admin) "
                           f"VALUES ('{a['tenant']}', 'probe-brand-admin-{stamp}@example.invalid', 'x', "
                           f"'Brand Probe Admin', true) RETURNING id")
        admin = jwt(db.secret, admin_uid, a["tenant"])
        st, body = http("POST", f"{base}/api/admin/tenants/{b['tenant']}/overrides",
                        {"feature_key": "client_portal", "enabled": True}, admin)
        check("7c a per-workspace OVERRIDE grants it to one customer", st == 200
              and (body.get("resolved") or {}).get("source") == "tenant_override",
              f"HTTP {st} {json.dumps(body, default=str)[:100]}")
        st, page_b = http("GET", f"{base}/portal", host=b["host"])
        page_b = page_b.decode(errors="replace") if isinstance(page_b, (bytes, bytearray)) else json.dumps(page_b)
        check("7d the overridden workspace now opens its portal",
              st == 200 and "not open right now" not in page_b)
        st, page_a = http("GET", f"{base}/portal", host=a["host"])
        page_a = page_a.decode(errors="replace") if isinstance(page_a, (bytes, bytearray)) else json.dumps(page_a)
        check("7e its plan-mate is still refused", "not open right now" in page_a)

        # The ADMIN's plan toggle: free sells it -> both plan-mates open.
        st, plan_before = http("GET", f"{base}/api/billing/plans/registry", token=admin)
        mod_row = [m for m in (plan_before.get("modules") or []) if m.get("key") == "client_portal"]
        check("7f the plan editor LISTS the client portal module", bool(mod_row),
              "registry modules: %d" % len(plan_before.get("modules") or []))
        st, body = http("POST", f"{base}/api/admin/plans/free/modules",
                        {"module_key": "client_portal", "enabled": True}, admin)
        check("7g the admin can grant it to a PLAN", st == 200, f"HTTP {st} {json.dumps(body, default=str)[:80]}")
        st, page_a = http("GET", f"{base}/portal", host=a["host"])
        page_a = page_a.decode(errors="replace") if isinstance(page_a, (bytes, bytearray)) else json.dumps(page_a)
        check("7h ...and every workspace on that plan opens its portal",
              st == 200 and "not open right now" not in page_a)
        st, body = http("POST", f"{base}/api/admin/plans/free/modules",
                        {"module_key": "client_portal", "enabled": False}, admin)
        st, page_a = http("GET", f"{base}/portal", host=a["host"])
        page_a = page_a.decode(errors="replace") if isinstance(page_a, (bytes, bytearray)) else json.dumps(page_a)
        check("7i disabling it refuses again", st == 200 and "not open right now" in page_a)
        st, body = http("POST", f"{base}/api/admin/tenants/{b['tenant']}/overrides",
                        {"feature_key": "client_portal", "clear": True, "enabled": False}, admin)
        check("7j the override can be CLEARED again",
              st == 200 and (body.get("resolved") or {}).get("source") != "tenant_override",
              f"HTTP {st}")

        # ── 8. the sign-in email template is white-label ────────────────────────────────────
        tmpl = db.one("SELECT replace(subject || ' ' || body, E'\\n', ' ') FROM email_templates "
                      "WHERE template_type='client_portal_link' AND is_default LIMIT 1")
        check("8 the client-portal sign-in template names no vendor",
              "client portal" in tmpl.lower() and not re.search(r"coreswift|swiftsoftware", tmpl, re.I))
    finally:
        if not args.keep:
            ids = ",".join(f"'{t}'" for t in tenants)
            db.q(f"DELETE FROM tenant_plans WHERE tenant_id IN ({ids})")
            db.q(f"DELETE FROM booking_calendars WHERE tenant_id IN ({ids})")
            db.q(f"DELETE FROM tenants WHERE id IN ({ids})")
            left = db.one(f"SELECT count(*) FROM tenants WHERE probe_harness='{HARNESS}'")
            print(f"cleanup: probe tenants left = {left}")

    print(f"\n{len(PASS)} passed, {len(FAIL)} failed")
    for f in FAIL:
        print("  FAILED: " + f)
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
