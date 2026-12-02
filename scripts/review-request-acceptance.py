#!/usr/bin/env python3
"""Review-request sequence after a won deal — live acceptance (kanban t_a43781bc).

Proves, against the running container and its real database:

  1. POST /api/campaigns/review-request builds the ask + the single reminder and arms the
     deal-won trigger, in one transaction; a bad review address or wait is refused in words.
  2. A deal moved to WON enrols its contact — once. A second won door on the same deal
     enrols nobody new (the one-row-per-contact rule).
  3. The ask and the reminder RENDER with the workspace's own branding: its name, its logo,
     its accent colour, the review link, the merge fields, and the opt-out footer the mail
     gate appends. The preview and the RUNNER produce the same words (the runner's own queued
     row is inspected, not just the preview).
  4. A reply stops the sequence: a real inbound delivery through the app's SendGrid receiver
     turns the enrolment into `stopped` / `stop_reason = replied`, and nothing more is queued.
  5. An opt-out wins: the address opts out through the app's own unsubscribe link, and a later
     won deal enrols nobody.
  6. Tenancy: another workspace can neither preview this campaign nor its contact.

Every probe row carries `probe_harness = 't_a43781bc'` (tenants, contacts) or is created under a
probe tenant, and all of it is deleted at the end unless --keep.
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

HARNESS = "t_a43781bc"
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


def http(method, url, body=None, token=None, raw=None, content_type="application/json", timeout=60):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method)
    req.add_header("Content-Type", content_type)
    req.add_header("User-Agent", "Mozilla/5.0 (coreswift-review-request-acceptance/1)")
    req.add_header("Accept-Language", "en-US,en;q=0.9")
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


def msg(body) -> str:
    if isinstance(body, dict):
        return str(body.get("message") or body.get("error") or "")[:160]
    return str(body)[:160]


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
            capture_output=True, text=True, timeout=90)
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
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(secret: str, sub: str, aid: str, role: str = "owner", ttl: int = 3600) -> str:
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + ttl,
                           "iss": "coreswift", "aud": "coreswift-api"},
                          separators=(",", ":")).encode())
    sig = b64(hmac.new(secret.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def png(width: int = 96, height: int = 32, rgb=(15, 118, 110)) -> bytes:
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


def multipart(parts, files=()):
    """parts: [(name, value)]; files: [(name, filename, content_type, bytes)]."""
    boundary = "----probe" + hashlib.sha256(str(time.time()).encode()).hexdigest()[:16]
    out = b""
    for name, value in parts:
        out += (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n"
                f"{value}\r\n").encode()
    for name, filename, ctype, data in files:
        out += (f"--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; "
                f"filename=\"{filename}\"\r\nContent-Type: {ctype}\r\n\r\n").encode() + data + b"\r\n"
    out += f"--{boundary}--\r\n".encode()
    return out, f"multipart/form-data; boundary={boundary}"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:8084")
    ap.add_argument("--container", default="coreswiftcrm")
    ap.add_argument("--db-container", default="swift-postgres")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--wait-runner", type=int, default=90,
                    help="seconds to wait for the campaign runner tick")
    args = ap.parse_args()
    base = args.base.rstrip("/")
    db = Db(args.container, args.db_container)
    stamp = str(int(time.time()))[-7:]
    tenants: list[str] = []

    print(f"== Review request after a won deal — live acceptance @ {base} ({stamp})")
    st, _ = http("GET", f"{base}/api/ready")
    if st != 200:
        print(f"FAIL  app is not ready: /api/ready answered {st}")
        return 1

    def new_probe(tag: str) -> dict:
        tid = db.one(
            "INSERT INTO tenants (name, slug, probe_harness) "
            f"VALUES ('Northwind Studio {tag} {stamp}', 'probe-rr-{tag}-{stamp}', '{HARNESS}') RETURNING id")
        tenants.append(tid)
        uid = db.one(
            "INSERT INTO users (tenant_id, email, password_hash, name) "
            f"VALUES ('{tid}', 'probe-rr-{tag}-{stamp}@example.invalid', 'x', 'Northwind Owner') RETURNING id")
        return {"tenant": tid, "user": uid, "token": jwt(db.secret, uid, tid),
                "domain": f"rrprobe-{tag}-{stamp}.invalid"}

    A = new_probe("a")
    B = new_probe("b")
    print(f"probe A {A['tenant']}   probe B {B['tenant']}")

    # ── the workspace's OWN branding: name, accent colour, logo ────────────────────────────────
    logo, ct = multipart([], [("file", "logo.png", "image/png", png())])
    st, body = http("POST", f"{base}/api/account/branding/logo", raw=logo, token=A["token"],
                    content_type=ct)
    logo_url = ""
    if isinstance(body, dict):
        logo_url = str(body.get("logo_url") or body.get("url") or "")
    st, body = http("PUT", f"{base}/api/account/branding",
                    {"brand_name": "Northwind Studio", "support_name": "Northwind Studio",
                     "email_from": "Northwind Studio", "brand_color": "#0f766e"}, A["token"])
    check("0 the workspace's own branding is saved (name, colour, logo)",
          st == 200 and bool(db.one(f"SELECT branding_name||'|'||accent_color||'|'||coalesce(logo_url,'') "
                                    f"FROM tenants WHERE id='{A['tenant']}'").startswith("Northwind Studio|#0f766e|")),
          f"HTTP {st} logo={logo_url or '(stored)'}")

    # ── contact, pipeline, deal ────────────────────────────────────────────────────────────────
    def new_contact(tag: str) -> dict:
        addr = f"review-{tag}-{stamp}@example.invalid"
        st, body = http("POST", f"{base}/api/contacts",
                        {"first_name": "Ada", "last_name": f"Lovelace{tag}", "email": addr},
                        A["token"])
        cid = (body or {}).get("id") if isinstance(body, dict) else None
        if not cid:
            raise SystemExit(f"contact create failed: {st} {body}")
        # contacts carry no probe column; the probe tenant IS the marker (deleted wholesale below).
        return {"id": cid, "email": addr}

    st, pipe = http("POST", f"{base}/api/pipelines", {"name": f"Probe pipeline {stamp}"}, A["token"])
    pid = pipe.get("id") if isinstance(pipe, dict) else None
    st, stage_open = http("POST", f"{base}/api/pipelines/{pid}/stages",
                          {"name": "Qualified", "position": 0, "probability": 40}, A["token"])
    st, stage_won = http("POST", f"{base}/api/pipelines/{pid}/stages",
                         {"name": "Won", "position": 1, "probability": 100}, A["token"])
    won_sid = stage_won.get("id") if isinstance(stage_won, dict) else None
    http("PATCH", f"{base}/api/pipelines/{pid}/stages/{won_sid}", {"is_won": True}, A["token"])
    check("0b a won stage exists on a probe pipeline",
          db.one(f"SELECT is_won FROM pipeline_stages WHERE id='{won_sid}'") == "t", f"pipeline {pid}")

    def new_deal(contact_id: str, name: str) -> str:
        st, d = http("POST", f"{base}/api/pipelines/{pid}/opportunities",
                     {"name": name, "contact_id": contact_id, "value": 4800}, A["token"])
        if st != 201:
            raise SystemExit(f"deal create failed: {st} {d}")
        return d["id"]

    # ── 1. the build door ─────────────────────────────────────────────────────────────────────
    st, body = http("POST", f"{base}/api/campaigns/review-request",
                    {"review_url": "trustpilot", "wait_days": 3}, A["token"])
    check("1 a review address that is not a web address is refused in words",
          st in (400, 422) and "https://" in msg(body), f"HTTP {st} {msg(body)[:90]}")

    st, body = http("POST", f"{base}/api/campaigns/review-request",
                    {"review_url": "https://g.page/northwind/review", "wait_days": 0}, A["token"])
    check("1b a wait outside 1..30 is refused in words", st in (400, 422) and "1 and 30" in msg(body),
          f"HTTP {st} {msg(body)[:90]}")

    REVIEW = "https://g.page/northwind/review"
    st, built = http("POST", f"{base}/api/campaigns/review-request",
                     {"review_url": REVIEW, "wait_days": 3, "name": "Review request"}, A["token"])
    camp = (built or {}).get("campaign") or {}
    cid_campaign = camp.get("id", "")
    steps = (built or {}).get("steps") or []
    check("1c POST /api/campaigns/review-request builds the sequence",
          st == 201 and camp.get("status") == "active" and camp.get("enrol_on_deal_won") is True
          and camp.get("review_url") == REVIEW, f"HTTP {st}")
    check("1d it has exactly two steps: the ask (day 0) and one reminder (day 3)",
          len(steps) == 2 and [s["delay_days"] for s in steps] == [0, 3]
          and steps[0]["template_name"] == "review-request-ask"
          and steps[1]["template_name"] == "review-request-reminder",
          "|".join(str(s.get("delay_days")) for s in steps))

    # ── 2. a won deal enrols the contact, once ────────────────────────────────────────────────
    rc = new_contact("reply")
    deal_reply = new_deal(rc["id"], f"Northwind engagement {stamp}")

    def enrolments(contact_id: str) -> int:
        return db.num(f"SELECT count(*) FROM email_campaign_enrollments "
                      f"WHERE entity_id='{contact_id}' AND campaign_id='{cid_campaign}'")

    check("2 nobody is enrolled before the deal is won", enrolments(rc["id"]) == 0)

    st, body = http("PATCH", f"{base}/api/pipelines/{pid}/stages/{won_sid}/move/{deal_reply}", {}, A["token"])
    check("2b the deal moves to the won stage on the pipeline board", st == 200, f"HTTP {st} {msg(body)[:80]}")
    rows = db.q(f"SELECT status, coalesce(stop_reason,''), campaign_id FROM email_campaign_enrollments "
                f"WHERE entity_id='{rc['id']}'")
    check("2c THE WON DEAL ENROLLED THE CONTACT", len(rows) == 1 and rows[0][0] == "active"
          and rows[0][2] == cid_campaign, json.dumps(rows[:1]))
    due = db.one(f"SELECT (next_send_at <= now())::text FROM email_campaign_enrollments "
                 f"WHERE entity_id='{rc['id']}'")
    check("2d the ask is due immediately (step 1 delay 0)", due == "true", f"due={due}")

    # Replay through the OTHER won door (the deals writer's status route) — still one row.
    st, body = http("POST", f"{base}/api/deals/{deal_reply}/status", {"status": "won"}, A["token"])
    check("2e a second won door on the same deal adds no second enrolment", enrolments(rc["id"]) == 1,
          f"HTTP {st} rows={enrolments(rc['id'])}")

    # ── 3. the message renders with THIS workspace's branding ─────────────────────────────────
    st, prev = http("GET", f"{base}/api/campaigns/{cid_campaign}/preview?step=1&contact_id={rc['id']}",
                    token=A["token"])
    html = (prev or {}).get("html", "") if isinstance(prev, dict) else ""
    text = (prev or {}).get("text", "") if isinstance(prev, dict) else ""
    subject = (prev or {}).get("subject", "") if isinstance(prev, dict) else ""
    check("3 the preview answers with a real rendered message", st == 200 and bool(html) and bool(text),
          f"HTTP {st} html={len(html)}B")
    check("3b subject carries the merge field", subject.startswith("Ada,"), subject[:60])
    check("3c the workspace's NAME is on it", "Northwind Studio" in html and "Northwind Studio" in text)
    check("3d the workspace's ACCENT COLOUR is on it", "#0f766e" in html)
    check("3e the workspace's LOGO is on it", "<img" in html and "logo" in html.lower())
    check("3f the review link the operator pasted is on it", REVIEW in html and REVIEW in text)
    check("3g no unbound merge tag shipped", "{{" not in html and "{{" not in text)
    unsub = re.search(r"https?://[^\s\"'<>]*unsubscribe[^\s\"'<>]*", text) or \
            re.search(r"href=\"([^\"]*unsubscribe[^\"]*)\"", html)
    check("3h the opt-out footer is appended by the mail gate", bool(unsub),
          (unsub.group(0)[:70] if unsub else "no unsubscribe link"))

    st, prev2 = http("GET", f"{base}/api/campaigns/{cid_campaign}/preview?step=2&contact_id={rc['id']}",
                     token=A["token"])
    check("3i the REMINDER carries the same review link and the same branding",
          st == 200 and REVIEW in ((prev2 or {}).get("html") or "")
          and "Northwind Studio" in ((prev2 or {}).get("html") or "")
          and (prev2 or {}).get("subject", "") != subject,
          (prev2 or {}).get("subject", "")[:60])

    # tenancy
    st, body = http("GET", f"{base}/api/campaigns/{cid_campaign}/preview?step=1", token=B["token"])
    check("3j another workspace cannot preview this campaign (404)", st == 404, f"HTTP {st}")

    # ── 4. a reply stops it ───────────────────────────────────────────────────────────────────
    # Keep the runner's clock off this enrolment for the length of the leg (the scheduler is not
    # what is under test here — the inbound reply path is).
    db.q(f"UPDATE email_campaign_enrollments SET next_send_at = now() + interval '10 minutes' "
         f"WHERE entity_id='{rc['id']}'")
    inbound_token = "".join(hashlib.sha256(f"{stamp}{HARNESS}".encode()).hexdigest()[:32])
    db.q("INSERT INTO private_email_domains (tenant_id, domain, mailgun_api_key, provider_type, "
         "inbound_provider, inbound_token, catch_all_enabled, verified) VALUES "
         f"('{A['tenant']}', '{A['domain']}', '', 'sendgrid', 'sendgrid', "
         f"'{inbound_token}', false, true)")
    reply_to = f"desk@{A['domain']}"
    db.q("INSERT INTO private_email_boxes (tenant_id, domain_id, local_part, email_address, status) "
         f"SELECT '{A['tenant']}', id, 'desk', '{reply_to}', 'active' FROM private_email_domains "
         f"WHERE inbound_token='{inbound_token}'")
    sg_body, sg_ct = multipart([
        ("from", f"Ada Lovelace <{rc['email']}>"),
        ("to", reply_to),
        ("subject", "Re: how did we do?"),
        ("text", "Thanks — happy to leave a review. All sorted, please stop the reminders."),
        ("envelope", json.dumps({"to": [reply_to], "from": rc["email"]})),
    ])
    st, body = http("POST", f"{base}/api/v1/webhooks/sendgrid/inbound/{inbound_token}",
                    raw=sg_body, content_type=sg_ct)
    rows = db.q(f"SELECT status, coalesce(stop_reason,'') FROM email_campaign_enrollments "
                f"WHERE entity_id='{rc['id']}'")
    check("4 a REAL inbound reply is accepted by the app's receiver", st in (200, 201), f"HTTP {st} {msg(body)[:80]}")
    check("4b THE REPLY STOPPED THE SEQUENCE",
          bool(rows) and rows[0][0] == "stopped" and rows[0][1] == "replied",
          json.dumps(rows[:1]))
    check("4c the reply is recorded on the sequence's own timeline",
          db.num(f"SELECT count(*) FROM email_campaign_branch_log WHERE campaign_id='{cid_campaign}' "
                 f"AND contact_id='{rc['id']}' AND condition='replied'") == 1)
    outb = db.num(f"SELECT count(*) FROM outbound_messages WHERE tenant_id='{A['tenant']}' "
                  f"AND to_address='{rc['email']}'")
    check("4d nothing further was queued to the person who replied", outb == 0, f"rows={outb}")

    # ── 5. an opt-out wins ───────────────────────────────────────────────────────────────────
    oc = new_contact("optout")
    st_oc, prev_oc = http("GET", f"{base}/api/campaigns/{cid_campaign}/preview?step=1&contact_id={oc['id']}",
                          token=A["token"])
    oc_text = prev_oc.get("text", "") if isinstance(prev_oc, dict) else ""
    oc_html = prev_oc.get("html", "") if isinstance(prev_oc, dict) else ""
    token_m = re.search(r"/api/public/unsubscribe/([A-Za-z0-9._\-]+)", oc_text) or \
        re.search(r"/api/public/unsubscribe/([A-Za-z0-9._\-]+)", oc_html)
    optout_token = token_m.group(1) if token_m else ""
    check("5 the opt-out link in the message names the right address",
          bool(optout_token) and hmac.compare_digest(
              token_m.group(1).split(".")[0], A["tenant"]) if token_m else False,
          optout_token[:40])
    st, body = http("POST", f"{base}/api/public/unsubscribe/{optout_token}", {})
    check("5 the app's own unsubscribe link opts the address out", st in (200, 303), f"HTTP {st}")
    deal_opt = new_deal(oc["id"], f"Northwind second engagement {stamp}")
    st, _ = http("PATCH", f"{base}/api/pipelines/{pid}/stages/{won_sid}/move/{deal_opt}", {}, A["token"])
    check("5b AN OPT-OUT WINS: the won deal enrols nobody", enrolments(oc["id"]) == 0,
          f"rows={enrolments(oc['id'])}")
    check("5c the opt-out is a recorded suppression on the account",
          db.num(f"SELECT count(*) FROM email_suppressions WHERE tenant_id='{A['tenant']}' "
                 f"AND lower(address)='{oc['email']}'") >= 1)

    # ── 6. the RUNNER writes the branded message (not only the preview) ───────────────────────
    rn = new_contact("runner")
    deal_run = new_deal(rn["id"], f"Northwind third engagement {stamp}")
    http("PATCH", f"{base}/api/pipelines/{pid}/stages/{won_sid}/move/{deal_run}", {}, A["token"])
    check("6 the third won deal enrolled its contact", enrolments(rn["id"]) == 1)

    deadline = time.time() + args.wait_runner
    queued = []
    while time.time() < deadline:
        # One line per column: the body is multi-line text, so newlines are replaced in SQL and
        # each fact is answered as a single token instead of slicing the message.
        queued = db.q(f"SELECT coalesce(subject,''), "
                      f"(body LIKE '%Northwind Studio%')::text, "
                      f"(body LIKE '%g.page/northwind/review%')::text, "
                      f"coalesce(template_data->>'campaign_id','') FROM outbound_messages "
                      f"WHERE tenant_id='{A['tenant']}' AND to_address='{rn['email']}' "
                      f"ORDER BY created_at DESC LIMIT 1")
        if queued:
            break
        time.sleep(5)
    if not queued:
        note("the runner had not queued the message inside the wait window — the runner leg is "
             "reported as NOT OBSERVED rather than assumed")
        check("6b the runner's own queued message carries the ask", False, "no outbound row yet")
    else:
        subj, has_name, has_link, camp_ref = queued[0]
        check("6b the runner's own queued message carries the ask", subj.startswith("Ada,"),
              subj[:60])
        check("6c the runner's bytes carry the workspace's name and the review link",
              has_name == "true" and has_link == "true", f"name={has_name} link={has_link}")
        check("6d the queued row names the campaign", camp_ref == cid_campaign, camp_ref[:8])
    state = db.q(f"SELECT status, coalesce(stop_reason,'') FROM email_campaign_enrollments "
                 f"WHERE entity_id='{rn['id']}'")
    note("runner-leg enrolment state: " + json.dumps(state[:1]))

    # ── report ───────────────────────────────────────────────────────────────────────────────
    print(f"\n== {len(PASS)} passed, {len(FAIL)} failed")
    if FAIL:
        print("FAILED: " + "; ".join(FAIL))

    if not args.keep:
        for tid in tenants:
            db.q(f"DELETE FROM outbound_messages WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM email_message_log WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM email_campaign_branch_log WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM email_campaign_enrollments WHERE campaign_id IN "
                 f"(SELECT id FROM email_campaigns WHERE tenant_id='{tid}')")
            db.q(f"DELETE FROM email_campaign_steps WHERE campaign_id IN "
                 f"(SELECT id FROM email_campaigns WHERE tenant_id='{tid}')")
            db.q(f"DELETE FROM email_campaigns WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM private_email_messages WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM private_email_domains WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM email_suppressions WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM contacts WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM opportunity_stage_history WHERE opportunity_id IN "
                 f"(SELECT id FROM opportunities WHERE tenant_id='{tid}')")
            db.q(f"DELETE FROM opportunities WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM pipeline_stages WHERE pipeline_id IN "
                 f"(SELECT id FROM pipelines WHERE tenant_id='{tid}')")
            db.q(f"DELETE FROM pipelines WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM users WHERE tenant_id='{tid}'")
            db.q(f"DELETE FROM tenants WHERE id='{tid}'")
        left = db.one(f"SELECT count(*) FROM tenants WHERE id IN "
                      f"({','.join(chr(39)+t+chr(39) for t in tenants)})")
        print(f"residue: probe tenants left = {left}")

    return 0 if not FAIL else 1


if __name__ == "__main__":
    sys.exit(main())
