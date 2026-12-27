#!/usr/bin/env python3
"""Welcome-automation acceptance — kanban t_ea3474c1, proved over real HTTP + the live DB.

Proves, in one run:
  A  every list in every workspace carries a welcome email + text automation (backfill census)
  B  a FRESH list is born with its automation: email ON at 60s, text OFF at 60s, marked draft
  C  editing one list (email off) leaves another list ON at 60s
  D  email-only contact -> ONE welcome email at ~60s to the provider, no text attempt, and the
     queue row itself executed on its 60s timer (not the next :00 pass)  [D6]
     ONE welcome per contact per channel, ACROSS LISTS (kanban t_b4dc54ed): a new contact already
     lands on the dynamic "All Prospects" list at creation, so ITS welcome is the one that goes and
     the list the owner adds them to must not send a second                                        [D7]
  E  the same contact joined twice, and then added to a SECOND list -> no second welcome
  F  consented phone, contact-local 20:xx -> the text is DEFERRED to 09:00 and the schedule says so
  G  phone but NO consent -> email only, member row says no consent, no text queued
  H  consented phone, contact-local 10:xx -> the text is attempted through the fleet gateway at ~60s
  I  the panel carries the gateway price and the monthly ceiling
Cleanup deletes every probe row by id and asserts the tenant's stable counts came back.
"""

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
from datetime import datetime, timezone

BASE = "http://127.0.0.1:8084"
TENANT = "7c1f787c-6f10-4c4d-ac24-71b82c38934e"  # SwiftSoftware workspace
LOG_PATH = "/opt/swift/audits/welcome-automation-%s.log" % datetime.now().strftime("%Y%m%d")
PASS, FAIL = [], []


def log(msg):
    line = msg if msg.startswith(("PASS", "FAIL", "==")) else "      " + msg
    print(line)
    with open(LOG_PATH, "a") as fh:
        fh.write(line + "\n")


def check(name, ok, detail=""):
    (PASS if ok else FAIL).append(name)
    log(("PASS  " if ok else "FAIL  ") + name + (("  [" + str(detail) + "]") if not ok else ""))


def http(method, path, body=None, token=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    req.add_header("Content-Type", "application/json")
    req.add_header("User-Agent", "coreswift-welcome-acceptance/1")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req, timeout=45) as r:
            raw = r.read().decode()
            return r.status, (json.loads(raw) if raw else {})
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw) if raw else {}
        except ValueError:
            return e.code, {"raw": raw}


def env(name):
    return subprocess.run(
        ["docker", "exec", "coreswiftcrm", "printenv", name],
        capture_output=True, text=True, check=True,
    ).stdout.strip()


PG = {
    "PGPASSWORD": None, "PGHOST": "127.0.0.1", "PGPORT": "5432",
    "PGUSER": None, "PGDATABASE": "coreswift_crm",
}


def init_pg():
    import re
    txt = open("/etc/swift/env/coreswift.env").read()
    m = re.search(r"MIGRATION_DATABASE_URL=postgres://([^:]+):([^@]+)@([^/:]+)(?::(\d+))?/(\S+)", txt)
    user, pw, host, port, db = m.groups()
    PG.update({"PGUSER": user, "PGPASSWORD": pw, "PGHOST": host, "PGPORT": port or "5432", "PGDATABASE": db})


def q(sql):
    out = subprocess.run(["psql", "-X", "-q", "-t", "-A", "-v", "ON_ERROR_STOP=1", "-c", sql],
                         capture_output=True, text=True, env={**os.environ, **PG})
    if out.returncode != 0:
        raise RuntimeError("psql failed: %s\n%s" % (out.stderr.strip(), sql))
    return out.stdout.strip()


def b64(b):
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def jwt(secret, sub, aid, role="owner", ttl=1800):
    now = int(time.time())
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps({"sub": sub, "aid": aid, "role": role, "iat": now, "exp": now + ttl,
                           "iss": "coreswift", "aud": "coreswift-api"}, separators=(",", ":")).encode())
    sig = b64(hmac.new(secret.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


def wait_outbound(contact_id, channel, timeout=150):
    """Poll for a non-queued outbound row for this contact+channel. Returns the row dict or None."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        rows = q("SELECT coalesce(json_agg(row_to_json(t)), '[]') FROM ("
                 "SELECT id, status, coalesce(error_message,'') AS error_message, "
                 "       to_address, provider, sent_at, created_at "
                 "  FROM outbound_messages WHERE contact_id = '%s' AND channel = '%s' "
                 " ORDER BY created_at) t" % (contact_id, channel))
        data = json.loads(rows or "[]")
        for row in data:
            if row["status"] not in ("queued", "sending"):
                return row
        time.sleep(3)
    return None


def main():
    init_pg()
    stamp = str(int(time.time()))[-6:]
    session = jwt(env("JWT_SECRET"),
                  q(f"SELECT id FROM users WHERE tenant_id='{TENANT}' ORDER BY created_at LIMIT 1"),
                  TENANT)
    created = {"lists": [], "contacts": [], "rules": [], "templates": []}
    log("== Welcome-automation acceptance %s (tenant %s, tag %s)" %
        (datetime.now(timezone.utc).isoformat(), TENANT, stamp))

    before = {
        "lists": int(q("SELECT count(*) FROM lists")),
        "contacts": int(q(f"SELECT count(*) FROM contacts WHERE tenant_id='{TENANT}'")),
        "rules": int(q(f"SELECT count(*) FROM automation_rules WHERE tenant_id='{TENANT}'")),
    }

    def new_list(name):
        st, b = http("POST", "/api/lists", {"name": name}, session)
        if st not in (200, 201):
            raise RuntimeError(f"list create failed: {st} {b}")
        created["lists"].append(b["id"])
        return b["id"]

    def new_contact(first, email=None, phone=None, tz=None, consent=None):
        body = {"first_name": first, "last_name": "Probe" + stamp}
        if email:
            body["email"] = email
        if phone:
            body["phone"] = phone
        st, b = http("POST", "/api/contacts", body, session)
        if st not in (200, 201):
            raise RuntimeError(f"contact create failed: {st} {b}")
        cid = b["id"]
        created["contacts"].append(cid)
        if tz or consent is not None:
            patch = {"timezone": tz} if tz else {}
            if consent is not None:
                patch["sms_opt_in"] = consent
                patch["sms_opt_in_source"] = "manual"
            st, b = http("PATCH", "/api/contacts/" + cid, patch, session)
            if st != 200:
                raise RuntimeError(f"contact patch failed: {st} {b}")
        return cid

    def join(list_id, contact_id):
        joined = datetime.now(timezone.utc)
        st, b = http("POST", f"/api/lists/{list_id}/members", {"contact_id": contact_id}, session)
        return st, b, joined

    def welcome(list_id):
        st, b = http("GET", f"/api/lists/{list_id}/welcome", None, session)
        if st != 200:
            raise RuntimeError(f"welcome read failed: {st} {b}")
        return b

    try:
        # ── A. backfill census ────────────────────────────────────────────────────────────────
        total = int(q("SELECT count(*) FROM lists"))
        missing_email = q("SELECT count(*) FROM lists l WHERE NOT EXISTS ("
                          "SELECT 1 FROM automation_rules r WHERE r.list_id=l.id AND r.action_type='send_email')")
        missing_sms = q("SELECT count(*) FROM lists l WHERE NOT EXISTS ("
                        "SELECT 1 FROM automation_rules r WHERE r.list_id=l.id AND r.action_type='send_sms')")
        inactive_email = q("SELECT count(*) FROM automation_rules WHERE list_id IS NOT NULL AND "
                           "action_type='send_email' AND is_active IS FALSE")
        check("A1 every list (%d) has a welcome email automation" % total, missing_email == "0", missing_email)
        check("A2 every list has a welcome text automation (off is still present)", missing_sms == "0", missing_sms)
        aff = q("SELECT id FROM lists WHERE name ILIKE 'affiliate%' ORDER BY created_at LIMIT 1")
        aff_rules = q("SELECT count(*) FROM automation_rules WHERE list_id='%s'" % aff) if aff else "0"
        check("A3 the Affiliates list carries both channels", aff_rules == "2", aff_rules)
        check("A4 email channels are ON by default (inactive=%s)" % inactive_email, inactive_email == "0", inactive_email)

        # ── B. a fresh list is born complete ──────────────────────────────────────────────────
        list_a = new_list("Probe Welcome A " + stamp)
        w = welcome(list_a)
        email, sms = w.get("email") or {}, w.get("sms") or {}
        check("B1 fresh list: email ON at 60s", email.get("on") is True and email.get("delay_seconds") == 60, email)
        check("B2 fresh list: text present but OFF at 60s", sms.get("on") is False and sms.get("delay_seconds") == 60, sms)
        check("B3 email body is a marked draft, not invented copy",
              "[Draft" in (email.get("body") or "") and "write your welcome message" in (email.get("body") or ""),
              (email.get("body") or "")[:80])
        check("B4 the automation is a ListAdded rule in the same transaction",
              q("SELECT count(*) FROM automation_rules WHERE list_id='%s' AND trigger_type='ListAdded'" % list_a) == "2")

        # ── C. editing one list leaves another alone ─────────────────────────────────────────
        list_b = new_list("Probe Welcome B " + stamp)
        st, _ = http("PUT", f"/api/lists/{list_b}/welcome", {"email": {"on": False}}, session)
        check("C1 turning list B's email OFF answered 200", st == 200, st)
        wb = welcome(list_b)
        wa = welcome(list_a)
        check("C2 list B is OFF", (wb.get("email") or {}).get("on") is False)
        check("C3 list A is still ON at 60s", (wa.get("email") or {}).get("on") is True and
              (wa.get("email") or {}).get("delay_seconds") == 60, wa.get("email"))

        # ── D. email-only join -> one email at ~60s, no text ─────────────────────────────────
        # THE DESTINATION IS A REAL, DELIVERABLE SINK (kanban t_ea3474c1). `@example.invalid` is
        # refused before the provider by design (`cannot_receive`), so the row ended `suppressed`
        # with no `sent_at` and the one thing this arm exists to measure — join to PROVIDER send —
        # was unmeasurable (`n/a`). `nobody-sink@xridedrivers.com` is the fleet's delivery sink: a
        # real mailbox that absorbs proof mail and is never the owner's inbox.
        SINK = "nobody-sink@xridedrivers.com"
        c_email = new_contact("Dana", email=SINK)
        st, b, joined = join(list_a, c_email)
        check("D1 email-only contact joined", st in (200, 201), f"{st} {b}")
        row = wait_outbound(c_email, "email", 160)
        if row and row.get("sent_at"):
            delta = (datetime.fromisoformat(row["sent_at"].replace("Z", "+00:00")) - joined).total_seconds()
        else:
            delta = None
        check("D2 one email left for the join", row is not None, row)
        check("D3 status is a provider outcome, not queued", row and row["status"] in ("sent", "suppressed", "failed"),
              (row or {}).get("status"))
        check("D4 join -> provider send is ~60s (measured %s)" % (round(delta, 1) if delta is not None else "n/a"),
              delta is not None and 50 <= delta <= 90, delta)
        # THE SENDER MUST WAKE AT THE DUE INSTANT (kanban t_ea3474c1). The 60-second pass alone
        # leaves a row queued at :18 executing at the next :00 — 88s measured — so this arm reads the
        # queue row itself: a welcome queued with a 60s wait must be executed within 80s of joining,
        # not merely "eventually". Without the service-scoped wake loop this reads ~88s+.
        # WHICH LIST'S RULE CARRIED IT: the contact's one welcome email, whichever welcome rule
        # queued it (kanban t_b4dc54ed — it is the catch-all list's rule that fires first now, so
        # naming this list's rule would be asking the engine for the row it deliberately skipped).
        wake = q("SELECT coalesce(round(extract(epoch FROM (d.updated_at - d.created_at))), 0) "
                 "FROM delayed_actions d JOIN automation_rules r ON r.id = d.source_rule_id "
                 "WHERE r.trigger_config->>'welcome' = 'true' AND r.action_type = 'send_email' "
                 "AND d.entity_id = '%s' AND d.executed = true ORDER BY d.created_at LIMIT 1" % c_email)
        wake_s = float(wake) if wake else None
        check("D6 the queue row executed on its 60s timer, not the next :00 pass (%.0fs)" % (wake_s or -1),
              wake_s is not None and 55 <= wake_s <= 80, wake)
        n_welcome = q("SELECT count(*) FROM delayed_actions d JOIN automation_rules r "
                      "ON r.id = d.source_rule_id WHERE d.entity_id = '%s' "
                      "AND r.trigger_config->>'welcome' = 'true' AND r.action_type = 'send_email'" % c_email)
        check("D7 exactly ONE welcome email was queued for the contact (list A queued no second)",
              n_welcome == "1", n_welcome)
        time.sleep(3)
        sms_rows = q("SELECT count(*) FROM outbound_messages WHERE contact_id='%s' AND channel='sms'" % c_email)
        check("D5 no text attempt for a contact with no number", sms_rows == "0", sms_rows)

        # ── E. joined twice, then onto a second list -> no second welcome ───────────────────
        # ONE welcome per contact per channel, across every list (kanban t_b4dc54ed). The
        # settlement count is taken first, and neither a re-join nor a second list may move it.
        time.sleep(12)
        settled = q("SELECT count(*) FROM outbound_messages WHERE contact_id='%s' AND channel='email'" % c_email)
        check("E0 the contact has exactly one welcome email settled before the second join",
              settled == "1", settled)
        st2, b2, _ = join(list_a, c_email)
        check("E1 the second join is refused as already a member", st2 in (400, 409), f"{st2} {b2}")
        time.sleep(10)
        n_email = q("SELECT count(*) FROM outbound_messages WHERE contact_id='%s' AND channel='email'" % c_email)
        check("E2 joining twice added no email (%s stayed %s)" % (settled, n_email),
              n_email == settled, f"settled={settled} after={n_email}")
        # A DIFFERENT LIST, email welcome ON (a fresh list is born that way): accepted, and silent.
        list_c = new_list("Probe Welcome C " + stamp)
        st3, b3, _ = join(list_c, c_email)
        check("E3 joining a SECOND list (C) is accepted", st3 in (200, 201), f"{st3} {b3}")
        time.sleep(10)
        n_email2 = q("SELECT count(*) FROM outbound_messages WHERE contact_id='%s' AND channel='email'" % c_email)
        check("E4 the second list sent no second welcome email (%s stayed %s)" % (settled, n_email2),
              n_email2 == settled, f"settled={settled} after C={n_email2}")
        w_rows = q("SELECT count(*) FROM delayed_actions d JOIN automation_rules r "
                   "ON r.id = d.source_rule_id WHERE d.entity_id = '%s' "
                   "AND r.trigger_config->>'welcome' = 'true'" % c_email)
        check("E5 the contact has exactly ONE welcome queue row for all three lists",
              w_rows == "1", w_rows)


        # ── F. consented phone at 20:xx local -> deferred to 09:00 ──────────────────────────
        st, _ = http("PUT", f"/api/lists/{list_a}/welcome", {"sms": {"on": True}}, session)
        check("F0 the text channel switched ON for list A", st == 200, st)
        c_night = new_contact("Nora", email=f"welcome-{stamp}-f@example.invalid",
                              phone="+13055550142", tz="America/New_York", consent=True)
        st, b, joined_f = join(list_a, c_night)
        check("F1 consented contact joined", st in (200, 201), f"{st} {b}")
        due = q("SELECT coalesce(json_agg(row_to_json(t)),'[]') FROM ("
                "SELECT d.execute_at, d.condition_config, d.executed FROM delayed_actions d "
                " JOIN automation_rules r ON r.id=d.source_rule_id "
                " WHERE r.list_id='%s' AND r.action_type='send_sms' AND d.entity_id='%s') t" % (list_a, c_night))
        rows = json.loads(due or "[]")
        check("F2 the text is queued, not dropped", len(rows) == 1, due)
        if rows:
            from zoneinfo import ZoneInfo
            at = datetime.fromisoformat(rows[0]["execute_at"].replace("Z", "+00:00"))
            local = at.astimezone(ZoneInfo("America/New_York"))
            check("F3 it waits for 09:00 contact-local (due %s local)" % local.strftime("%Y-%m-%d %H:%M"),
                  local.hour == 9 and local.minute <= 1, rows[0]["execute_at"])
            cond = rows[0].get("condition_config") or {}
            check("F4 the schedule records WHY it waits (quiet hours, deferred_until)",
                  cond.get("deferred_for_quiet_hours") is True and bool(cond.get("deferred_until")),
                  cond)
        time.sleep(3)
        sms_now = q("SELECT count(*) FROM outbound_messages WHERE contact_id='%s' AND channel='sms'" % c_night)
        check("F5 nothing texted before the window opens", sms_now == "0", sms_now)

        # ── G. phone, no consent -> email only, row says so ─────────────────────────────────
        c_noc = new_contact("Neil", email=f"welcome-{stamp}-g@example.invalid",
                            phone="+13055550143", tz="Asia/Tokyo")
        st, b, _ = join(list_a, c_noc)
        check("G1 contact with a number but no opt-in joined", st in (200, 201), f"{st} {b}")
        members = http("GET", f"/api/lists/{list_a}/members", None, session)[1].get("members") or []
        mine = [m for m in members if m.get("contact_id") == c_noc]
        check("G2 the member row says SMS: no consent",
              bool(mine) and mine[0].get("sms_state") == "no_consent", mine[:1])
        time.sleep(3)
        check("G3 no text was queued for an unconsented number",
              q("SELECT count(*) FROM delayed_actions d JOIN automation_rules r ON r.id=d.source_rule_id "
                "WHERE r.action_type='send_sms' AND d.entity_id='%s'" % c_noc) == "0")

        # ── H. consented phone inside the window -> gateway attempt at ~60s ─────────────────
        c_day = new_contact("Dee", email=f"welcome-{stamp}-h@example.invalid",
                            phone="+13055550144", tz="Asia/Tokyo", consent=True)
        st, b, joined_h = join(list_a, c_day)
        check("H1 consented contact (local morning) joined", st in (200, 201), f"{st} {b}")
        row_h = wait_outbound(c_day, "sms", 160)
        check("H2 the text was attempted through the fleet gateway", row_h is not None, row_h)
        if row_h:
            check("H3 the attempt names the gateway (provider=%s)" % row_h.get("provider"),
                  row_h.get("provider") == "missedcallrespondr", row_h.get("provider"))
            check("H4 the row carries the gateway's own verdict", row_h["status"] in ("sent", "refused", "failed"),
                  row_h["status"])
            log("      gateway verdict: %s — %s" % (row_h["status"], row_h.get("error_message") or "delivered"))
        email_h = wait_outbound(c_day, "email", 20)
        check("H5 the consenting contact still got the welcome email", email_h is not None)

        # ── I. the panel carries price and ceiling ──────────────────────────────────────────
        check("I1 the panel carries the gateway price", isinstance(w.get("sms_price_cents_per_message"), int) and
              w["sms_price_cents_per_message"] > 0, w.get("sms_price_cents_per_message"))
        check("I2 the panel carries the monthly ceiling", isinstance(w.get("sms_monthly_cap_cents"), int) and
              w["sms_monthly_cap_cents"] > 0, w.get("sms_monthly_cap_cents"))
        check("I3 the gateway's readiness is stated", "connected" in (w.get("sms_gateway") or {}),
              w.get("sms_gateway"))
    finally:
        # ── cleanup by captured id, then prove the tenant came back ─────────────────────────
        for cid in created["contacts"]:
            q("DELETE FROM outbound_messages WHERE contact_id='%s'" % cid)
            q("DELETE FROM delayed_actions WHERE entity_id='%s'" % cid)
            q("DELETE FROM list_members WHERE contact_id='%s'" % cid)
            q("DELETE FROM contacts WHERE id='%s'" % cid)
        for lid in created["lists"]:
            q("DELETE FROM automation_rules WHERE list_id='%s'" % lid)  # cascades delayed/source links
            q("DELETE FROM lists WHERE id='%s'" % lid)
        q("DELETE FROM message_templates WHERE tenant_id='%s' AND name LIKE 'Welcome %%Probe Welcome%%'" % TENANT)
        after = {
            "lists": int(q("SELECT count(*) FROM lists")),
            "contacts": int(q(f"SELECT count(*) FROM contacts WHERE tenant_id='{TENANT}'")),
            "rules": int(q(f"SELECT count(*) FROM automation_rules WHERE tenant_id='{TENANT}'")),
        }
        check("Z1 probe rows are gone; the workspace is back to its own lists/contacts/rules",
              before == after, f"{before} -> {after}")
        log("== %d passed, %d failed — transcript %s" % (len(PASS), len(FAIL), LOG_PATH))
    sys.exit(0 if not FAIL else 1)


if __name__ == "__main__":
    main()
