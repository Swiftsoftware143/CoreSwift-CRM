#!/usr/bin/env python3
"""Clients / Portal screen — live acceptance (kanban t_43877c1d).

Proves, against the running container and its real database, the whole operator journey the screen
puts in front of a tenant:

  1. GET /api/portal-admin/clients  — every client with a DERIVED state (not_invited first);
  2. INVITE  — a token row, a queued email carrying the TENANT's name and logo (and no vendor
     string anywhere), and the link in that email really signs the client in;
  3. the row shows ACTIVE after the first sign-in, with the time;
  4. COPY LINK — a link handed back in the response and NO email sent;
  5. RESEND  — the previous link is refused and the new one works;
  6. REVOKE  — the outstanding link AND a session already open both stop working immediately;
  7. a non-client address is refused with the sentence the door has always used;
  8. the invite cap refuses the fourth emailed link inside an hour, naming the wait;
  9. the door ENFORCES the plan feature server-side, in words, and a per-workspace override opens it;
 10. every portal surface and the invite email name no vendor.

Every probe row carries `probe_harness = 't_43877c1d'` and is deleted at the end.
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

HARNESS = "t_43877c1d"
PASS: list[str] = []
FAIL: list[str] = []
VENDOR = re.compile(r"coreswift|swiftsoftware", re.I)


def check(name: str, ok: bool, detail: str = "") -> None:
    (PASS if ok else FAIL).append(name)
    print(("PASS  " if ok else "FAIL  ") + name + (f"  [{detail}]" if detail else ""))


def http(method: str, url: str, body=None, token: str | None = None,
         host: str | None = None, raw: bytes | None = None,
         content_type: str = "application/json"):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", content_type)
    req.add_header("User-Agent", "coreswift-portal-clients-acceptance/1")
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


def text_of(body) -> str:
    if isinstance(body, (bytes, bytearray)):
        return body.decode(errors="replace")
    return json.dumps(body, default=str)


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


def png(width: int = 40, height: int = 16, rgb=(14, 116, 144)) -> bytes:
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


def token_from(text: str) -> str | None:
    m = re.search(r"#t=([A-Za-z0-9_\-]{20,})", text)
    return m.group(1) if m else None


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

    print(f"== CoreSwift Clients / portal — live acceptance @ {base} ({stamp})")
    st, _ = http("GET", f"{base}/api/ready")
    if st != 200:
        print(f"FAIL  app is not ready: /api/ready answered {st}")
        return 1

    def new_probe(tag: str) -> dict:
        tid = db.one(
            "INSERT INTO tenants (name, slug, probe_harness) "
            f"VALUES ('Portal Probe {tag} {stamp}', 'probe-portal-{tag}-{stamp}', '{HARNESS}') RETURNING id")
        tenants.append(tid)
        uid = db.one(
            "INSERT INTO users (tenant_id, email, password_hash, name) "
            f"VALUES ('{tid}', 'probe-portal-{tag}-{stamp}@example.invalid', 'x', 'Portal Probe {tag}') RETURNING id")
        domain = f"portalprobe-{tag}-{stamp}.invalid"
        return {"tenant": tid, "user": uid, "token": jwt(db.secret, uid, tid),
                "domain": domain, "host": f"portal.{domain}"}

    def add_contact(t: dict, tag: str) -> str:
        email = f"probe-client-{tag}-{stamp}@example.invalid"
        db.q("INSERT INTO contacts (tenant_id, first_name, last_name, email) "
             f"VALUES ('{t['tenant']}', 'Client', '{tag}', '{email}')")
        return email

    def invites_sent(t: dict, email: str) -> int:
        return int(db.one(
            "SELECT count(*) FROM outbound_messages "
            f"WHERE tenant_id='{t['tenant']}' AND lower(to_address)='{email}'"))

    a = new_probe("a")
    b = new_probe("b")
    print(f"probe A {a['tenant']}  probe B {b['tenant']}")
    try:
        # ── 0. a business with its own brand, portal address and two clients ────────────────
        st, body = http("PUT", f"{base}/api/account/branding", {
            "brand_name": "Portal Probe Co", "support_name": "Portal Probe Support",
            "email_from": "Portal Probe", "brand_color": "#0e7490"}, a["token"])
        check("0 branding saved", st == 200, f"HTTP {st}")
        mp_body, ct = multipart("file", "logo.png", "image/png", png())
        st, _ = http("POST", f"{base}/api/account/branding/logo", raw=mp_body,
                     token=a["token"], content_type=ct)
        check("0b logo uploaded", st == 200, f"HTTP {st}")
        db.q("INSERT INTO portal_hosts (tenant_id, domain, is_active) VALUES "
             f"('{a['tenant']}', '{a['domain']}', true) ON CONFLICT (tenant_id) DO NOTHING")
        db.q("INSERT INTO portal_hosts (tenant_id, domain, is_active) VALUES "
             f"('{b['tenant']}', '{b['domain']}', true) ON CONFLICT (tenant_id) DO NOTHING")
        client1 = add_contact(a, "one")
        client2 = add_contact(a, "two")

        # ── 1. the screen's read ─────────────────────────────────────────────────────────────
        st, d = http("GET", f"{base}/api/portal-admin/clients", token=a["token"])
        states = {c["email"]: c["state"] for c in (d.get("clients") or [])}
        check("1 GET /api/portal-admin/clients answers", st == 200 and d.get("domain") == a["domain"],
              f"HTTP {st}")
        check("1b both clients are listed NOT INVITED (derived, never guessed)",
              states.get(client1) == "not_invited" and states.get(client2) == "not_invited",
              json.dumps(states))
        check("1c the portal address is the business's own",
              (d.get("portal_url") or "") == f"https://portal.{a['domain']}", str(d.get("portal_url")))

        # ── 2. INVITE: a token row, a branded email, and a link that really signs in ────────
        st, d = http("POST", f"{base}/api/portal-admin/invite", {"email": client1}, a["token"])
        check("2 invite answers sent", st == 200 and d.get("emailed") is True, f"HTTP {st} {text_of(d)[:120]}")
        check("2b it does NOT hand the credential back when it mailed it", d.get("link") in (None, ""))
        tok = db.q("SELECT used_at IS NULL, expires_at > now() + interval '25 minutes', "
                   "       expires_at < now() + interval '35 minutes' "
                   f"FROM portal_login_tokens WHERE tenant_id='{a['tenant']}' "
                   f"AND lower(address)='{client1}'")
        check("2c one single-use token row, good for ~30 minutes",
              len(tok) == 1 and tok[0] == ["t", "t", "t"], json.dumps(tok))
        # Flattened in SQL: the row parser reads ONE line per row, so a body with newlines would be
        # truncated at the first one (the reason the branding harness does the same).
        mail = db.one("SELECT replace(subject || ' ' || COALESCE(body, ''), E'\\n', ' ') "
                      "FROM outbound_messages "
                      f"WHERE tenant_id='{a['tenant']}' AND lower(to_address)='{client1}' "
                      "ORDER BY created_at DESC LIMIT 1")
        check("2d the email carries the TENANT's name", "Portal Probe Co" in mail, mail[:80].replace("\n", " "))
        check("2e ...and the tenant's own logo, served from the tenant's host",
              f"https://portal.{a['domain']}/portal/logo" in mail, "")
        check("2f ...and no vendor string anywhere in it", not VENDOR.search(mail), "")
        check("2g ...and a link on the tenant's portal host",
              f"https://portal.{a['domain']}/#t=" in mail, "")
        token1 = token_from(mail)
        check("2h the emailed link carries a token", bool(token1))
        st, page = http("GET", f"{base}/portal", host=a["host"])
        page_txt = text_of(page)
        check("2i the portal page is the tenant's and names no vendor",
              st == 200 and "Portal Probe Co" in page_txt and not VENDOR.search(page_txt), f"HTTP {st}")

        st, d = http("POST", f"{base}/api/portal/link/consume", {"token": token1}, host=a["host"])
        grant = d.get("token") if isinstance(d, dict) else None
        check("2j the emailed link signs the client in", st == 200 and bool(grant), f"HTTP {st}")
        req = urllib.request.Request(f"{base}/api/portal/me")
        req.add_header("x-portal-token", grant or "")
        req.add_header("Host", a["host"])
        req.add_header("X-Forwarded-Host", a["host"])
        req.add_header("User-Agent", "coreswift-portal-clients-acceptance/1")
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                me = json.loads(r.read().decode() or "{}")
                st = r.status
        except urllib.error.HTTPError as e:
            st, me = e.code, {}
        check("2k ...and the session reads who they are, as the business",
              st == 200 and me.get("business") == "Portal Probe Co", f"HTTP {st} {text_of(me)[:90]}")

        # ── 3. the row shows ACTIVE after the first sign-in ─────────────────────────────────
        st, d = http("GET", f"{base}/api/portal-admin/clients", token=a["token"])
        row = next((c for c in (d.get("clients") or []) if c["email"] == client1), {})
        check("3 the row is ACTIVE with a last sign-in time", row.get("state") == "active"
              and bool(row.get("last_sign_in_at")), json.dumps(row, default=str)[:120])
        check("3b ...and it records WHO sent it", bool(row.get("last_sent_by")),
              str(row.get("last_sent_by")))
        act = [x for x in (d.get("activity") or []) if (x.get("email") or "") == client1]
        check("3c the activity trail answers 'did we send it?'", bool(act)
              and act[0].get("action") in ("portal.invite", "portal.copy_link"), json.dumps(act[:1], default=str))

        # ── 4. COPY LINK: a link in the response, and nothing mailed ────────────────────────
        before = invites_sent(a, client1)
        st, d = http("POST", f"{base}/api/portal-admin/invite",
                     {"email": client1, "send": False}, a["token"])
        link = d.get("link") if isinstance(d, dict) else None
        check("4 copy link returns a usable link", st == 200 and bool(link)
              and f"https://portal.{a['domain']}/#t=" in (link or ""), f"HTTP {st}")
        check("4b ...and sends no email", invites_sent(a, client1) == before,
              f"{before} -> {invites_sent(a, client1)}")
        token_copy = token_from(link or "")
        check("4c ...whose link signs in too",
              http("POST", f"{base}/api/portal/link/consume", {"token": token_copy},
                   host=a["host"])[0] == 200)

        # ── 5. RESEND invalidates the previous link ────────────────────────────────────────
        st, _ = http("POST", f"{base}/api/portal-admin/invite", {"email": client2}, a["token"])
        first = token_from(db.one("SELECT replace(COALESCE(body, ''), E'\\n', ' ') "
                                   "FROM outbound_messages "
                                  f"WHERE tenant_id='{a['tenant']}' AND lower(to_address)='{client2}' "
                                  "ORDER BY created_at DESC LIMIT 1"))
        st, _ = http("POST", f"{base}/api/portal-admin/invite", {"email": client2}, a["token"])
        second = token_from(db.one("SELECT replace(COALESCE(body, ''), E'\\n', ' ') "
                                   "FROM outbound_messages "
                                   f"WHERE tenant_id='{a['tenant']}' AND lower(to_address)='{client2}' "
                                   "ORDER BY created_at DESC LIMIT 1"))
        check("5 resend issues a different link", bool(first) and bool(second) and first != second)
        st_old, _ = http("POST", f"{base}/api/portal/link/consume", {"token": first}, host=a["host"])
        check("5b the PREVIOUS link is refused", st_old == 401, f"HTTP {st_old}")
        st_new, dnew = http("POST", f"{base}/api/portal/link/consume", {"token": second}, host=a["host"])
        dnew = dnew if isinstance(dnew, dict) else {}
        check("5c the new link works", st_new == 200 and bool(dnew.get("token")), f"HTTP {st_new}")

        # ── 6. REVOKE ends the link AND the session already open ───────────────────────────
        live = dnew.get("token") if isinstance(dnew, dict) else None
        before_me = None
        r2 = urllib.request.Request(f"{base}/api/portal/me")
        r2.add_header("x-portal-token", live or "")
        r2.add_header("Host", a["host"])
        r2.add_header("X-Forwarded-Host", a["host"])
        r2.add_header("User-Agent", "coreswift-portal-clients-acceptance/1")
        try:
            with urllib.request.urlopen(r2, timeout=30) as r:
                before_me = r.status
        except urllib.error.HTTPError as e:
            before_me = e.code
        check("6 the client is signed in before the revoke", before_me == 200, f"HTTP {before_me}")
        st, d = http("POST", f"{base}/api/portal-admin/revoke", {"email": client2}, a["token"])
        check("6b revoke answers with the sentence", st == 200 and d.get("revoked") is True
              and bool(d.get("detail")), f"HTTP {st}")
        try:
            with urllib.request.urlopen(r2, timeout=30) as r:
                after_me = r.status
        except urllib.error.HTTPError as e:
            after_me = e.code
        check("6c the OPEN session is refused on its next request", after_me == 401, f"HTTP {after_me}")
        st, _ = http("POST", f"{base}/api/portal/link/consume", {"token": second}, host=a["host"])
        check("6d ...and the outstanding link is dead too", st == 401, f"HTTP {st}")
        st, d = http("GET", f"{base}/api/portal-admin/clients", token=a["token"])
        row2 = next((c for c in (d.get("clients") or []) if c["email"] == client2), {})
        check("6e the row says the access is gone", row2.get("state") in ("revoked", "expired", "not_invited"),
              json.dumps(row2, default=str)[:110])

        # ── 7. a non-client is refused with the sentence ───────────────────────────────────
        st, d = http("POST", f"{base}/api/portal-admin/invite",
                     {"email": f"stranger-{stamp}@example.invalid"}, a["token"])
        msg = (d.get("message") or d.get("error") or "") if isinstance(d, dict) else ""
        check("7 a non-client address is REFUSED in words", st == 404
              and "not a contact of this workspace" in msg, f"HTTP {st} {msg[:80]}")

        # ── 8. the cap: the fourth emailed link inside an hour is refused ──────────────────
        # client1 has had ONE emailed link (step 2) and one copy (step 4); copies are not counted, so
        # two more emails fit under the cap of three and the third attempt is the fourth link sent.
        results = [http("POST", f"{base}/api/portal-admin/invite", {"email": client1}, a["token"])[0]
                   for _ in range(3)]
        st, d = http("POST", f"{base}/api/portal-admin/invite", {"email": client1}, a["token"])
        msg = (d.get("message") or d.get("error") or "") if isinstance(d, dict) else ""
        check("8 three emails inside the hour are allowed, the fourth is not",
              results == [200, 200, 429], str(results))
        check("8b the FOURTH is refused, naming the wait", st == 429 and "in the last hour" in msg,
              f"HTTP {st} {msg[:90]}")
        check("8c ...and it offers the copied link instead", "Copy sign-in link" in msg, msg[:120])

        # ── 9. the door enforces the plan feature, both ways ──────────────────────────────
        free = db.one("SELECT id FROM plans WHERE slug='free'")
        db.q("INSERT INTO tenant_plans (tenant_id, plan_id, billing_cycle, status) "
             f"VALUES ('{b['tenant']}', '{free}', 'monthly', 'active') "
             "ON CONFLICT (tenant_id) DO UPDATE SET plan_id = EXCLUDED.plan_id")
        admin_uid = db.one("INSERT INTO users (tenant_id, email, password_hash, name, is_platform_admin) "
                           f"VALUES ('{b['tenant']}', 'probe-portal-admin-{stamp}@example.invalid', 'x', "
                           f"'Portal Probe Admin', true) RETURNING id")
        admin = jwt(db.secret, admin_uid, b["tenant"])
        client3 = add_contact(b, "three")

        def plan_toggle(on: bool) -> int:
            return http("POST", f"{base}/api/admin/plans/free/modules",
                        {"module_key": "client_portal", "enabled": on}, admin)[0]

        st_first, d_first = http("POST", f"{base}/api/portal-admin/invite",
                                 {"email": client3}, b["token"])
        if st_first == 200:
            # The plan sells it today: the admin turning it OFF must close the door.
            check("9 turning the module OFF on the plan is accepted", plan_toggle(False) == 200)
            st_off, d_off = http("POST", f"{base}/api/portal-admin/invite",
                                 {"email": client3}, b["token"])
            check("9b the door restores the plan grant", plan_toggle(True) == 200)
        else:
            st_off, d_off = st_first, d_first
        msg_off = (d_off.get("message") or d_off.get("error") or "") if isinstance(d_off, dict) else ""
        check("9c a workspace whose plan has no client portal is REFUSED, in words",
              st_off == 402 and "client portal" in msg_off.lower(),
              f"HTTP {st_off} {msg_off[:90]}")
        st, d = http("POST", f"{base}/api/admin/tenants/{b['tenant']}/overrides",
                     {"feature_key": "client_portal", "enabled": True}, admin)
        st_inv, d_inv = http("POST", f"{base}/api/portal-admin/invite", {"email": client3}, b["token"])
        check("9d a per-workspace OVERRIDE opens exactly that workspace",
              st == 200 and st_inv == 200, f"override HTTP {st}, invite HTTP {st_inv}")
        http("POST", f"{base}/api/admin/tenants/{b['tenant']}/overrides",
             {"feature_key": "client_portal", "clear": True, "enabled": False}, admin)
        st_back, d_back = http("POST", f"{base}/api/portal-admin/invite",
                               {"email": client3}, b["token"])
        msg_back = (d_back.get("message") or d_back.get("error") or "") if isinstance(d_back, dict) else ""
        check("9e clearing the override closes it again",
              st_back == 402 and "client portal" in msg_back.lower(), f"HTTP {st_back}")

        # ── 10. no vendor string on any client-facing surface ─────────────────────────────
        st, page = http("GET", f"{base}/portal", host=a["host"])
        st2, page2 = http("GET", f"{base}/portal/", host=a["host"])
        check("10 the portal page (and its slash twin) name no vendor",
              not VENDOR.search(text_of(page)) and not VENDOR.search(text_of(page2)), f"HTTP {st}/{st2}")
        mails = db.q("SELECT body FROM outbound_messages "
                     f"WHERE tenant_id='{a['tenant']}' AND channel='email'")
        v = [m[0][:40] for m in mails if VENDOR.search(m[0])]
        check("10b no portal email carries a vendor string", not v, f"{len(mails)} mails, {v[:2]}")
    finally:
        if not args.keep:
            ids = ",".join(f"'{t}'" for t in tenants)
            db.q(f"DELETE FROM tenant_plans WHERE tenant_id IN ({ids})")
            db.q(f"DELETE FROM tenants WHERE id IN ({ids})")
            left = db.one(f"SELECT count(*) FROM tenants WHERE probe_harness='{HARNESS}'")
            left_tok = db.one(f"SELECT count(*) FROM portal_login_tokens WHERE tenant_id IN ({ids})")
            left_mail = db.one(f"SELECT count(*) FROM outbound_messages WHERE tenant_id IN ({ids})")
            print(f"cleanup: probe tenants left = {left}; tokens {left_tok}; mails {left_mail}")

    print(f"\n{len(PASS)} passed, {len(FAIL)} failed")
    for f in FAIL:
        print("  FAILED: " + f)
    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
