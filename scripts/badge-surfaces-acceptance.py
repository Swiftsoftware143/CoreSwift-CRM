#!/usr/bin/env python3
"""ACCEPTANCE — ARCHITECTURE 4.18, the powered-by badge on EVERY public surface (kanban t_11f89f00).

One probe workspace, minted here and deleted by id in the same run, on ITS OWN plan (free at mint),
then flipped to the plan that carries `badge_removal` and back. Arms:

  A  free plan, CLIENT PORTAL (/portal on a portal.<domain> host): both derived lines + the claim link.
  B  free plan, SUPPORT PORTAL (/s/<tenant>/support): both derived lines + the claim link, and the
     OLD typed "Powered by CoreSwift CRM" foot line is gone (one badge, not two).
  C  free plan, SHARED REPORT (/api/public/growth/report/<token>): both derived lines + the link.
  D  free plan, CALENDAR payload regression (/api/public/booking/badge): badge present (surface=calendar,
     so line 2 says calendar and can never say CRM/card).
  E  blank favicon: the support and report pages carry no icon tag pointing at this product's assets.
  F  AGENCY plan (features->>'badge_removal' = true): all four surfaces render NO badge.
  G  back on free: the portal page carries the badge again (control — the absence in F was the plan).
Residue: tenants with this run's slug = 0 after teardown; no mail is sent (example.invalid addresses).
"""
import json
import re
import sys
import time
import urllib.error
import urllib.request

sys.path.insert(0, "/root/.hermes/skills/infrastructure/test-mail-hygiene/scripts")
import probe_tenant as pt  # noqa: E402

BASE = "http://127.0.0.1:8084"
TAG = "probe-badge-%d" % int(time.time())
EMAIL = "%s@example.invalid" % TAG
PASSWORD = "Pb-" + __import__("secrets").token_urlsafe(12)  # generated, never a literal
CLAIM = "https://app.coreswiftcrm.com/register/"
UA = ("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) "
      "Chrome/131.0 Safari/537.36")
FAILS = []


def say(ok, label, detail=""):
    print(("PASS " if ok else "FAIL ") + label + ((" :: " + str(detail)) if detail else ""), flush=True)
    if not ok:
        FAILS.append(label)


def req(method, path, body=None, token=None, host=None):
    r = urllib.request.Request(
        BASE + path, data=json.dumps(body).encode() if body is not None else None, method=method
    )
    r.add_header("User-Agent", UA)
    r.add_header("Content-Type", "application/json")
    r.add_header("X-Swift-Harness", TAG)
    if token:
        r.add_header("Authorization", "Bearer " + token)
    if host:
        r.add_header("Host", host)
    try:
        with urllib.request.urlopen(r, timeout=25) as resp:
            raw = resp.read().decode()
            try:
                return resp.status, json.loads(raw)
            except Exception:
                return resp.status, {"raw": raw}
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, {"raw": raw}


def page(path, host=None):
    r = urllib.request.Request(BASE + path)
    r.add_header("User-Agent", UA)
    if host:
        r.add_header("Host", host)
    try:
        with urllib.request.urlopen(r, timeout=25) as resp:
            return resp.status, resp.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def owner_sql(q):
    conn = pt._conn("coreswift")
    rc, out, err = pt._sql(conn, q)
    if rc != 0:
        raise RuntimeError("sql failed: %s" % err)
    return out


def badge_lines(body):
    """The two derived lines as rendered, in order."""
    return re.findall(r"(Powered by CoreSwift|Claim your free [A-Za-z]+)", body)


def has_badge(body, surface_line):
    return ("cs-powered-badge" in body and "Powered by CoreSwift" in body
            and surface_line in body and CLAIM in body)


minted = None
tid = None
share_token = None
try:
    pt.reap_stale("coreswift")
    pt.precheck("coreswift")

    st, body = req("POST", "/api/auth/register", {
        "email": EMAIL, "password": PASSWORD, "name": "Badge Surface Probe",
        "account_name": TAG,
    })
    say(st == 201, "register probe account", "status=%s" % st)
    if st != 201:
        print(json.dumps(body)[:400], flush=True)
        raise SystemExit(1)
    token = body["access_token"]
    tid = body["account"]["id"]
    slug = body["account"]["slug"]
    minted = pt.claim("coreswift", tid, EMAIL, TAG)
    print("MINTED %s slug=%s" % (tid, slug), flush=True)

    # The portal address this workspace publishes (unique per tenant, own domain).
    portal_domain = "%s.example.invalid" % TAG
    owner_sql(
        "insert into public.portal_hosts (tenant_id, domain, is_active) "
        "values ('%s', '%s', true) on conflict (tenant_id) do update set domain = excluded.domain,"
        " is_active = true;" % (tid, portal_domain)
    )
    portal_host = "portal." + portal_domain

    # A shared monthly report, the shape the renderer reads.
    share_token = "probe-" + TAG
    payload = {
        "client": {"name": "Badge Probe Client"}, "month": "2026-12",
        "leads": {"total": 3, "by_source": [{"source": "probe", "count": 3}]},
        "calls": {"total": 1, "minutes": 5}, "reviews": {"asked": 2},
        "rankings": {"top_deals": [], "top_contacts": []},
    }
    owner_sql(
        "insert into public.client_report_shares (tenant_id, client_id, month, token, payload) "
        "values ('%s', gen_random_uuid(), '2026-12', '%s', '%s'::jsonb) "
        "on conflict (tenant_id, client_id, month) do nothing;"
        % (tid, share_token, json.dumps(payload).replace("'", "''"))
    )

    # ── A. client portal, free plan ──────────────────────────────────────────
    st, body = page("/portal", host=portal_host)
    say(st == 200 and has_badge(body, "Claim your free CRM"),
        "A free plan client portal carries both lines and the link", "status=%s" % st)
    say(st == 200 and badge_lines(body)[:2] == ["Powered by CoreSwift", "Claim your free CRM"],
        "A the portal's two lines are the derived pair, in order", badge_lines(body)[:2])

    # ── B. support portal, free plan ─────────────────────────────────────────
    st, body = page("/s/%s/support" % tid)
    say(st == 200 and has_badge(body, "Claim your free CRM"),
        "B free plan support portal carries both lines and the link", "status=%s" % st)
    say(body.count("Powered by CoreSwift") == 1,
        "B exactly ONE attribution on the support page (the typed foot line is gone)",
        body.count("Powered by CoreSwift"))

    # ── C. shared report, free plan ──────────────────────────────────────────
    st, body = page("/api/public/growth/report/%s" % share_token)
    say(st == 200 and has_badge(body, "Claim your free CRM"),
        "C free plan shared report carries both lines and the link", "status=%s" % st)
    crc = st

    # ── D. calendar payload regression (surface-specific line) ───────────────
    st, body = req("GET", "/api/public/booking/badge?w=%s" % slug)
    b = body.get("badge") if isinstance(body, dict) else None
    say(st == 200 and isinstance(b, dict) and b.get("line2") == "Claim your free calendar",
        "D calendar surface still says 'Claim your free calendar' (never CRM/card)",
        "status=%s badge=%s" % (st, b))

    # ── E. blank favicon stays blank ─────────────────────────────────────────
    for label, host, path in [("support", None, "/s/%s/support" % tid),
                              ("report", None, "/api/public/growth/report/%s" % share_token)]:
        st, body = page(path, host=host)
        # Comments are stripped first: a comment that DESCRIBES the rule ("never /favicon.ico")
        # is not an icon reference, and matching it would fail the arm on its own prose.
        live = re.sub(r"<!--.*?-->", "", body, flags=re.S)
        icon_ok = ('rel="icon" href="data:image/svg+xml' in live
                   and "favicon.ico" not in live and "/favicon" not in live)
        say(icon_ok, "E %s page declares a blank icon and never points at our assets" % label,
            "status=%s" % st)

    # ── F. the plan that includes removal hides it, server-side ──────────────
    owner_sql(
        "update public.tenant_plans set plan_id = (select id from public.plans where slug='agency'),"
        " feature_overrides = coalesce(feature_overrides, '{}'::jsonb) - 'badge_removal',"
        " updated_at = now() where tenant_id = '%s' and status = 'active';" % tid
    )
    st, p = page("/portal", host=portal_host)
    say(st == 200 and "Powered by CoreSwift" not in p and "cs-powered-badge" not in p,
        "F agency plan: the client portal carries NO badge", "status=%s" % st)
    st, s = page("/s/%s/support" % tid)
    say(st == 200 and "Powered by CoreSwift" not in s,
        "F agency plan: the support portal carries NO badge", "status=%s" % st)
    st, r = page("/api/public/growth/report/%s" % share_token)
    say(st == 200 and "Powered by CoreSwift" not in r,
        "F agency plan: the shared report carries NO badge", "status=%s" % st)
    st, body = req("GET", "/api/public/booking/badge?w=%s" % slug)
    say(st == 200 and (body.get("badge", "missing") is None),
        "F agency plan: the calendar payload carries NO badge", "status=%s body=%s" % (st, body))

    # ── G. control: back on free, the badge returns ──────────────────────────
    owner_sql(
        "update public.tenant_plans set plan_id = (select id from public.plans where slug='free'),"
        " updated_at = now() where tenant_id = '%s' and status = 'active';" % tid
    )
    st, p = page("/portal", host=portal_host)
    say(st == 200 and has_badge(p, "Claim your free CRM"),
        "G control: back on free the portal carries the badge again", "status=%s" % st)

    print("CRC-ON-REPORT %s" % crc, flush=True)
except SystemExit:
    raise
except Exception as e:  # noqa: BLE001
    print("EXCEPTION %s: %s" % (type(e).__name__, e), flush=True)
    FAILS.append("exception")
finally:
    try:
        if minted and tid:
            owner_sql("delete from public.portal_hosts where tenant_id = '%s';" % tid)
        if minted and share_token:
            owner_sql("delete from public.client_report_shares where token = '%s';" % share_token)
    except Exception as e:  # noqa: BLE001
        print("cleanup warn %s" % e, flush=True)
    if minted:
        print("TEARDOWN %s" % pt.teardown("coreswift", minted), flush=True)
    left = pt.count_tag("coreswift", TAG)
    print("RESIDUE tenants with slug %s = %d" % (TAG, left), flush=True)
    if left:
        FAILS.append("residue")
    print("ACCEPTANCE RC=%d fails=%d" % (0 if not FAILS else 1, len(FAILS)), flush=True)
    if FAILS:
        print("FAILED: " + ", ".join(FAILS), flush=True)
