#!/usr/bin/env python3
"""Live proof of CoreSwift-CRM's in-app sign-in attempt guard (kanban t_7be42aa6).

Every arm below is one acceptance line of the card, driven against the app's OWN port
(127.0.0.1:8084), so nginx's edge zone cannot answer on the app's behalf.

  A control       : one wrong password on a fresh address + fresh IP -> 401 (the guard does not
                    refuse ordinary traffic)
  B ladder        : 5 wrong passwords for one address from one IP -> 401 x5, 6th -> 429 with the
                    fleet sentence, `retry_after_seconds` in the body AND a `Retry-After` header
  C account-keyed : the same address from a DIFFERENT IP -> 429 (the ACCOUNT is locked, not the IP)
  D db shape      : one row per key, attempts=5, offence=1, locked_until in the future, login bucket only
  E success first : the correct password BEFORE the limit -> 200, and the account's counter is CLEARED
                    (a good sign-in never locks anybody out and never leaves a half-count behind)
  F success late  : the correct password DURING a lock -> 429 with minutes remaining, from the
                    locked IP and from a different one (no bypass by changing address)
  G reset bucket  : forgot-password hammered 6x -> 429 on its own sentence and its own bucket, and the
                    sign-in door for that same address still answers 401 (buckets cannot cross-lock)
  H audit         : one `audit_logs` row (action auth.login_locked) on the workspace + one structured
                    WARN in the app log per lock, carrying a MASKED address (never the full one)
  I cleanup       : every row this probe created is gone (guard rows by key, user, tenant, audit rows)
  J after cleanup : the address signs in normally again (401 on a wrong password, no stuck lock)

Probe rows follow the fleet convention: addresses on `probe.invalid`, an `X-Swift-Harness` header on
every request, a `tenants.probe_harness` marker on the probe tenant, and deletion by captured id/key.
"""
import hashlib
import json
import os
import random
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request

BASE = "http://127.0.0.1:8084"
RUN = int(time.time())
TAG = "attguard+%d" % RUN
EMAIL_UNKNOWN = TAG + "@probe.invalid"          # no account behind it
EMAIL_RESET = TAG + "-reset@probe.invalid"      # reset-bucket arm
EMAIL_USER = TAG + "-user@probe.invalid"        # the real probe account (arms E/F)
PASSWORD = "probe-correct-%d" % RUN
WRONG = "not-the-password-%d" % random.randint(1000, 9999)
HARNESS = "attguard-probe-%d" % RUN
UA = ("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) "
      "Chrome/131.0.0.0 Safari/537.36")


def sha(s):
    return hashlib.sha256(s.encode()).hexdigest()


def env_url():
    for p in ("/etc/swift/env/coreswiftcrm.env", "/etc/swift/env/coreswift.env"):
        if os.path.exists(p):
            for line in open(p):
                if line.startswith("DATABASE_URL="):
                    return line.split("=", 1)[1].strip().strip('"').strip("'")
    raise SystemExit("no DATABASE_URL")


DB = env_url()


def psql(q):
    r = subprocess.run(["psql", DB, "-At", "-c", q], capture_output=True, text=True)
    if r.returncode != 0 or "ERROR:" in r.stderr:
        raise SystemExit("psql error: " + r.stderr.strip().splitlines()[0] + " q=" + q)
    return [ln for ln in r.stdout.splitlines() if ln.strip()]


def argon2_hash(password):
    """The app verifies argon2 PHC strings; hash with the interpreter that has argon2-cffi."""
    code = ("import sys;from argon2 import PasswordHasher;"
            "print(PasswordHasher().hash(sys.argv[1]))")
    r = subprocess.run(["/usr/bin/python3.12", "-c", code, password],
                       capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit("argon2 helper failed: " + r.stderr.strip()[:200])
    return r.stdout.strip()


def call(path, body, ip, method="POST"):
    req = urllib.request.Request(
        BASE + path, data=json.dumps(body).encode(), method=method,
        headers={"Content-Type": "application/json", "User-Agent": UA,
                 "X-Real-IP": ip, "X-Swift-Harness": HARNESS})
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode()


def login(ip, email=EMAIL_UNKNOWN, password=WRONG):
    return call("/api/auth/login", {"email": email, "password": password}, ip)


def forgot(ip, email):
    return call("/api/auth/forgot-password", {"email": email}, ip)


def fresh_ip():
    return "198.51.100.%d" % random.randint(2, 250)


IP_A, IP_B, IP_C, IP_D, IP_E, IP_F, IP_G, IP_H, IP_I = (fresh_ip() for _ in range(9))

# Keys this probe will create and must delete (scope, key_kind, key_hash).
keys = set()
account_keys = {EMAIL_UNKNOWN: sha(EMAIL_UNKNOWN), EMAIL_RESET: sha(EMAIL_RESET),
                EMAIL_USER: sha(EMAIL_USER)}
for ip in (IP_A, IP_B, IP_C, IP_D, IP_E, IP_F, IP_G, IP_H, IP_I):
    keys.add(("ip", sha(ip)))
for k in account_keys.values():
    keys.add(("account", k))

tenant_id = None
user_id = None
audit_ids = []
results = {}
fails = []


def check(name, ok, detail):
    results[name] = ("PASS" if ok else "FAIL", detail)
    if not ok:
        fails.append(name + ": " + detail)


def guard_sql_ids():
    return ",".join("('%s','%s')" % (kind, h) for kind, h in keys)


try:
    # ── Fixture: a probe tenant + a probe account whose password we know ────────────────────────
    # Marked in the creating statement (fleet convention): the tenant carries probe_harness at birth,
    # so no account-level audit can mistake it for a customer.
    tenant_id = psql(
        "insert into tenants (name, slug, probe_harness) values "
        "('Probe Attempt Guard', 'probe-%s', 'attguard-probe') returning id" % TAG)[0]
    user_id = psql(
        "insert into users (tenant_id, email, password_hash, name) values "
        "('%s', '%s', '%s', 'Probe Attempt Guard') returning id"
        % (tenant_id, EMAIL_USER, argon2_hash(PASSWORD)))[0]
    check("0 fixture tenant+user created",
          bool(tenant_id) and bool(user_id), "tenant=%s user=%s" % (tenant_id, user_id))

    # ── A: control — an ordinary wrong password is still a plain 401 ───────────────────────────
    st, hd, body = login(IP_A, email=TAG + "-control@probe.invalid")
    check("A control 401", st == 401 and "Too many attempts" not in body,
          "status=%s body=%s" % (st, body[:160]))

    # ── B: the ladder — 5 failures, the 6th is a lock ──────────────────────────────────────────
    ladder = []
    for _ in range(5):
        st, hd, body = login(IP_B, email=EMAIL_UNKNOWN)
        ladder.append(st)
        time.sleep(0.25)
    check("B1 five failures are 401", ladder == [401] * 5, "statuses=%s" % ladder)

    st, hd, body = login(IP_B, email=EMAIL_UNKNOWN)
    ra_hdr = hd.get("retry-after", "")
    check("B2 sixth is 429 + Retry-After header",
          st == 429 and ra_hdr.isdigit(), "status=%s retry-after=%r body=%s" % (st, ra_hdr, body[:200]))
    check("B3 fleet sentence",
          "Too many attempts. Try again in 15 minutes, or reset your password." in body,
          "body=%s" % body[:200])
    try:
        ra = int(ra_hdr or 0)
    except ValueError:
        ra = 0
    check("B4 retry_after ~15min (header and body agree)",
          850 <= ra <= 900 and ('"retry_after_seconds":%d' % ra) in body.replace(" ", ""),
          "header=%s body=%s" % (ra, body[:200]))

    # ── C: account-keyed — a different address for the same account is still refused ──────────
    st, hd, body = login(IP_C, email=EMAIL_UNKNOWN)
    check("C account-keyed 429 from a new IP",
          st == 429 and "Too many attempts" in body, "status=%s body=%s" % (st, body[:160]))

    # ── D: the database shape ──────────────────────────────────────────────────────────────────
    rows = psql("select scope||'|'||key_kind||'|'||attempts||'|'||offence_count||'|'||"
                "(locked_until > now())::text from auth_attempt_guards where key_hash in ('%s','%s')"
                % (account_keys[EMAIL_UNKNOWN], sha(IP_B)))
    got = sorted("|".join(r.split("|")[:2]) for r in rows)
    check("D1 both keys locked in db", got == ["login|account", "login|ip"], "rows=%s" % rows)
    check("D2 attempts=5 and offence counted, lock in the future",
          all(r.split("|")[2] == "5" and r.split("|")[3] == "1" and r.split("|")[4] == "true"
              for r in rows) and len(rows) == 2, "rows=%s" % rows)
    scopes = psql("select distinct scope from auth_attempt_guards where key_hash in ('%s','%s')"
                  % (account_keys[EMAIL_UNKNOWN], sha(IP_B)))
    check("D3 login bucket only", scopes == ["login"], "scopes=%s" % scopes)

    # ── E: the correct password BEFORE the limit is a normal 200, and the counter is cleared ──
    st1, _, _ = login(IP_E, email=EMAIL_USER, password=WRONG)
    st2, _, _ = login(IP_E, email=EMAIL_USER, password=WRONG + "x")
    st3, _, ok_body = login(IP_E, email=EMAIL_USER, password=PASSWORD)
    check("E1 correct password before the limit -> 200",
          [st1, st2, st3] == [401, 401, 200] and "access_token" in ok_body,
          "statuses=%s body=%s" % ([st1, st2, st3], ok_body[:120]))
    left = psql("select count(*) from auth_attempt_guards where scope='login' and key_kind='account' "
                "and key_hash='%s'" % account_keys[EMAIL_USER])
    check("E2 a successful sign-in clears the account counter", left == ["0"], "rows=%s" % left)

    # ── F: the correct password DURING a lock is still refused, from the locked IP and another ─
    for _ in range(5):
        st, _, _ = login(IP_F, email=EMAIL_USER, password=WRONG)
        time.sleep(0.25)
    check("F1 five failures on the probe account are 401", st == 401, "status=%s" % st)
    st_locked, hd_locked, body_locked = login(IP_F, email=EMAIL_USER, password=PASSWORD)
    minutes_ok = "Too many attempts. Try again in " in body_locked and "minutes" in body_locked
    check("F2 correct password during the lock -> 429 with minutes",
          st_locked == 429 and minutes_ok and hd_locked.get("retry-after", "").isdigit(),
          "status=%s retry-after=%s body=%s" % (st_locked, hd_locked.get("retry-after"), body_locked[:200]))
    st_other, _, _ = login(IP_H, email=EMAIL_USER, password=PASSWORD)
    check("F3 a new IP does not unlock the account", st_other == 429, "status=%s" % st_other)

    # ── G: the reset door has its OWN bucket and cannot cross-lock sign-in ─────────────────────
    reset_statuses = []
    hd_r, body_r = {}, ""
    for _ in range(6):
        st, hd_r, body_r = forgot(IP_G, EMAIL_RESET)
        reset_statuses.append(st)
        time.sleep(0.25)
    ra_r = hd_r.get("retry-after", "")
    # The reset door answers on its OWN sentence (\"too many reset requests\") — naming the door the
    # caller is on — but the SHAPE the standard fixes is identical: 429 + `Retry-After` + minutes.
    check("G1 forgot-password hammered 6x -> 429 in its own bucket",
          reset_statuses[:5] == [200] * 5 and reset_statuses[5] == 429
          and "Too many" in body_r and "minutes" in body_r and ra_r.isdigit(),
          "statuses=%s retry-after=%s body=%s" % (reset_statuses, ra_r, body_r[:160]))
    st_login, _, _ = login(IP_I, email=EMAIL_RESET)
    check("G2 a reset-bucket lock does not lock sign-in", st_login == 401, "status=%s" % st_login)
    reset_rows = psql("select key_kind||'|'||attempts||'|'||(locked_until > now())::text "
                      "from auth_attempt_guards where scope='reset_mail' and key_hash in ('%s','%s')"
                      % (account_keys[EMAIL_RESET], sha(IP_G)))
    check("G3 the lock lives in the reset_mail scope, both keys",
          sorted(r.split("|")[0] for r in reset_rows) == ["account", "ip"]
          and all(r.endswith("|true") for r in reset_rows), "rows=%s" % reset_rows)

    # ── K: the ladder — a SECOND lock on the same key is longer, not 15 minutes again ─────────
    # Fast-forward the probe's own rows past their lock (fixture control, not a code path) so the
    # next failure trips the next rung instead of waiting 15 real minutes.
    psql("update auth_attempt_guards set locked_until = now() - interval '1 second' "
         "where scope='login' and key_hash in ('%s','%s')"
         % (account_keys[EMAIL_UNKNOWN], sha(IP_B)))
    st, _, _ = login(IP_B, email=EMAIL_UNKNOWN)
    st2, hd_k, body_k = login(IP_B, email=EMAIL_UNKNOWN)
    ladder_second = hd_k.get("retry-after", "")
    offence = psql("select offence_count||'|'||attempts from auth_attempt_guards "
                   "where scope='login' and key_kind='account' and key_hash='%s'"
                   % account_keys[EMAIL_UNKNOWN])
    check("K1 second lock backs off to 30 minutes",
          st == 401 and st2 == 429 and ladder_second.isdigit() and 1700 <= int(ladder_second) <= 1800
          and "30 minutes" in body_k,
          "statuses=%s,%s retry-after=%s body=%s" % (st, st2, ladder_second, body_k[:160]))
    check("K2 the offence counter advanced to 2", offence == ["2|6"], "row=%s" % offence)

    # ── H: one audit line per lock, masked, where the operator can read it ────────────────────
    audit = psql("select id||'|'||action||'|'||(changes->>'masked_email')||'|'||"
                 "(changes->>'lock_seconds') from audit_logs where tenant_id='%s' "
                 "and action in ('auth.login_locked','auth.reset_locked') order by created_at"
                 % tenant_id)
    audit_ids = [r.split("|")[0] for r in audit]
    masked_ok = all("***" in r.split("|")[2] and EMAIL_USER not in r and EMAIL_RESET not in r
                    for r in audit)
    check("H1 audit_logs rows for every lock, address masked",
          len(audit) >= 2 and masked_ok and any("auth.login_locked" in r for r in audit),
          "rows=%s" % audit)
    logline = subprocess.run(
        ["docker", "logs", "coreswiftcrm", "--since", "25m"], capture_output=True, text=True)
    # The container's tracing output is colourised, and the escapes sit INSIDE `event="…"` — strip
    # them first or a literal grep reads zero while the line is plainly there.
    app_log = re.sub(r"\x1b\[[0-9;]*m", "", logline.stdout + logline.stderr)
    n_warn = app_log.count('event="auth_attempt_lock"')
    check("H2 structured WARN per lock in the app log", n_warn >= 2, "warn_lines=%d" % n_warn)
    check("H3 the WARN never carries the whole address",
          EMAIL_USER not in app_log and EMAIL_UNKNOWN not in app_log,
          "full address found in app log" if EMAIL_USER in app_log else "masked")
finally:
    # ── I: every row this probe created is deleted, by captured id/key ────────────────────────
    try:
        psql("delete from auth_attempt_guards where (key_kind, key_hash) in (%s)" % guard_sql_ids())
    except SystemExit as e:
        print("cleanup(guards):", e)
    if tenant_id:
        try:
            psql("delete from audit_logs where tenant_id='%s'" % tenant_id)
        except SystemExit as e:
            print("cleanup(audit):", e)
    if user_id:
        try:
            psql("delete from users where id='%s'" % user_id)
        except SystemExit as e:
            print("cleanup(user):", e)
    if tenant_id:
        try:
            psql("delete from tenants where id='%s'" % tenant_id)
        except SystemExit as e:
            print("cleanup(tenant):", e)

    residue = psql("select "
                   "(select count(*) from auth_attempt_guards where (key_kind,key_hash) in (%s))"
                   "||'|'||(select count(*) from users where email like '%s%%')"
                   "||'|'||(select count(*) from tenants where probe_harness='attguard-probe' "
                   "and slug='probe-%s')"
                   "||'|'||(select count(*) from audit_logs where tenant_id='%s')"
                   % (guard_sql_ids(), TAG, TAG, tenant_id or "00000000-0000-0000-0000-000000000000"))
    check("I cleanup residue 0 (guards|users|tenants|audit)",
          residue == ["0|0|0|0"], "counts=%s" % residue)

# ── J: after cleanup the address is usable again (the lock was the row, not a stuck state) ────
st, _, body = login(fresh_ip(), email=EMAIL_UNKNOWN)
check("J post-cleanup 401 again", st == 401 and "Too many attempts" not in body,
      "status=%s" % st)

for k in sorted(results):
    print("%-52s %s  %s" % (k, results[k][0], results[k][1]))
print("FAILS=%d" % len(fails))
sys.exit(1 if fails else 0)
