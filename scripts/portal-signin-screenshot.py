#!/usr/bin/env python3
"""Portal sign-in page, photographed (kanban t_43877c1d).

The white-label rule is proved twice: by a grep of the served page for a vendor string (the
acceptance script), and by LOOKING at it — a screenshot of the page a client opens, on the
business's own host, with the business's logo and accent colour.

Creates one probe workspace (`probe_harness='t_43877c1d'`), renders /portal through real Chromium
with the portal hostname resolved to the container, and deletes the workspace afterwards.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import os
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request
import zlib
from urllib.parse import unquote, urlparse

HARNESS = "t_43877c1d"


def http(method, url, body=None, token=None, host=None, raw=None, content_type="application/json"):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", content_type)
    req.add_header("User-Agent", "coreswift-portal-shot/1")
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


def b64(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(secret, sub, aid, role="owner"):
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + 1800,
                           "iss": "coreswift", "aud": "coreswift-api"},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(secret.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def png(width=180, height=48, rgb=(12, 74, 110)):
    """A mark, not a blank bar: two blocks and a gap, so the screenshot SHOWS a logo."""
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    raw = b""
    for y in range(height):
        row = b""
        for x in range(width):
            if x < 30 or (60 <= x < 110):
                row += bytes(rgb)
            elif x < 130:
                row += bytes((255, 255, 255))
            else:
                row += bytes((226, 232, 240))
        raw += b"\x00" + row
    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    ap.add_argument("--container", default="coreswiftcrm")
    ap.add_argument("--db-container", default="swift-postgres")
    ap.add_argument("--out", default="/root/.hermes/cache/scratch/portal-signin.png")
    ap.add_argument("--keep", action="store_true")
    args = ap.parse_args()

    url = subprocess.run(["docker", "exec", args.container, "printenv", "DATABASE_URL"],
                         capture_output=True, text=True, check=True).stdout.strip()
    secret = subprocess.run(["docker", "exec", args.container, "printenv", "JWT_SECRET"],
                            capture_output=True, text=True, check=True).stdout.strip()
    u = urlparse(url)
    user, password = unquote(u.username or "swift"), unquote(u.password or "")
    name = unquote(u.path).lstrip("/")

    def q(sql):
        out = subprocess.run(["docker", "exec", "-i", "-e", f"PGPASSWORD={password}",
                              args.db_container, "psql", "-U", user, "-d", name, "-At", "-v",
                              "ON_ERROR_STOP=1", "-c", sql], capture_output=True, text=True)
        if out.returncode != 0:
            raise SystemExit(out.stderr.strip()[:300])
        # RETURNING answers on the first line; the command tag (INSERT 0 1) follows it.
        return (out.stdout.strip().splitlines() or [""])[0]

    stamp = str(int(time.time()))[-7:]
    tid = q("INSERT INTO tenants (name, slug, probe_harness) VALUES "
            f"('Giraudy Capital {stamp}', 'probe-shot-{stamp}', '{HARNESS}') RETURNING id")
    uid = q("INSERT INTO users (tenant_id, email, password_hash, name) VALUES "
            f"('{tid}', 'shot-{stamp}@example.invalid', 'x', 'Shot') RETURNING id")
    tok = jwt(secret, uid, tid)
    domain = f"portal-shot-{stamp}.invalid"
    try:
        http("PUT", f"{args.base}/api/account/branding",
             {"brand_name": "Giraudy Capital", "support_name": "Giraudy Capital Support",
              "email_from": "Giraudy Capital", "brand_color": "#0c4a6e"}, tok)
        boundary = "----shot" + stamp
        body = (f"--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"logo.png\"\r\n"
                f"Content-Type: image/png\r\n\r\n").encode() + png() + f"\r\n--{boundary}--\r\n".encode()
        st, _ = http("POST", f"{args.base}/api/account/branding/logo", raw=body, token=tok,
                     content_type=f"multipart/form-data; boundary={boundary}")
        print("logo upload:", st)
        q("INSERT INTO portal_hosts (tenant_id, domain, is_active) VALUES "
          f"('{tid}', '{domain}', true) ON CONFLICT (tenant_id) DO UPDATE SET domain = EXCLUDED.domain")
        # the page as a client sees it, fetched on the business's own host
        st, page = http("GET", f"{args.base}/portal", host=f"portal.{domain}")
        text = page.decode(errors="replace") if isinstance(page, (bytes, bytearray)) else str(page)
        stl, _ = http("GET", f"{args.base}/portal/logo", host=f"portal.{domain}")
        print("page:", st, "brand:", "Giraudy Capital" in text, "vendor:", "coreswift" in text.lower(),
              "img tag:", "<img" in text, "logo route:", stl)
        port = urlparse(args.base).port or 80
        cmd = [
            "chromium", "--headless=new", "--no-sandbox", "--disable-gpu", "--hide-scrollbars",
            f"--screenshot={args.out}", "--window-size=1280,860",
            "--virtual-time-budget=6000",
            f"--host-resolver-rules=MAP portal.{domain} 127.0.0.1:{port}",
            f"http://portal.{domain}/portal",
        ]
        env = dict(os.environ, HOME="/root")
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=120, env=env)
        print("chromium rc:", r.returncode, (r.stderr or "")[-160:].replace("\n", " "))
        print("shot:", args.out, os.path.getsize(args.out) if os.path.exists(args.out) else "MISSING")
    finally:
        if not args.keep:
            q(f"DELETE FROM tenants WHERE id = '{tid}'")
            print("cleanup: probe tenants left =", q(f"SELECT count(*) FROM tenants WHERE probe_harness='{HARNESS}'"))


if __name__ == "__main__":
    sys.exit(main())
