#!/usr/bin/env python3
"""render-support-portal.py — the ONE writer of the static support-portal page.

WHY THIS EXISTS (kanban t_8c5891d4)
-----------------------------------
`public/support-portal.html` is not a page, it is the TEMPLATE the app renders per workspace:
`src/tickets/portal.rs` embeds it with `include_str!` and substitutes `__TENANT_ID__`,
`__BRAND_NAME__`, `__BRAND_COLOR__` and `__BRAND_LOGO__` for the workspace that owns the link.

The same document is ALSO published as a static page on two hosts, for the visitor who reaches
coreswiftcrm.com/support-portal.html or app.coreswiftcrm.com/support-portal.html with no workspace
link. Nothing substituted those tokens on that path, so the copies on disk were produced BY HAND.
That is the defect this script closes: a hand-made snapshot of a template drifts from it silently,
and the fleet's parity gate can only see "the template and the page differ" — which is true by
construction and therefore unreadable as a signal.

So: the template stays the single authoring place, and this script derives the artifact.
  scripts/render-support-portal.py --render    # stdout: the rendered page
  scripts/render-support-portal.py --check     # exit 1 if the artifact or either served copy is stale
  scripts/render-support-portal.py --publish   # write artifact + both served roots, verified

The rendered artifact is tracked at `www-app/coreswift/support-portal.html` (the app publisher
`bin/deploy-coreswift-app.sh` ships that file to the app root), and the marketing root is declared
to take its bytes from that artifact (`RENDERED_FROM` in fleet/marketing-www-parity.py) instead of
from the token-bearing template. Change the copy ONCE, in the template, then run --publish.

STATIC DEFAULTS. With no workspace behind the link there is no tenant, no logo and no brand row, so
the artifact renders the fleet defaults the page already shipped with: brand "CoreSwift CRM",
colour #2563eb, no logo image, empty tenant id. The page's own script recognises an unsubstituted
tenant and switches to its "open the link the business sent you" state, which is the correct thing
to show at a URL that is not tied to a workspace.
"""
from __future__ import annotations

import argparse
import hashlib
import html
import os
import shutil
import sys

REPO = os.environ.get("SP_REPO") or os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TEMPLATE = os.path.join(REPO, "public", "support-portal.html")
ARTIFACT = os.path.join(REPO, "www-app", "coreswift", "support-portal.html")
NGINX = os.environ.get("SP_NGINX") or "/opt/swift/nginx"
SERVED_ROOTS = ("www/coreswift", "www-app/coreswift")

# The fleet defaults, matching what both served copies already carried before this script existed
# (measured 2026-12-01: served == template with exactly these four substitutions, no other delta).
BRAND_NAME = "CoreSwift CRM"
BRAND_COLOR = "#2563eb"
BRAND_LOGO = ""
TENANT_ID = ""


def render() -> str:
    """The static page: the template with the four tokens substituted, escaped as portal.rs does."""
    with open(TEMPLATE, encoding="utf-8") as fh:
        page = fh.read()
    # Same order and same escaping as src/tickets/portal.rs (esc() = & < > ").
    esc = lambda s: html.escape(s, quote=True)  # noqa: E731
    page = page.replace("__TENANT_ID__", esc(TENANT_ID))
    page = page.replace("__BRAND_NAME__", esc(BRAND_NAME))
    page = page.replace("__BRAND_COLOR__", esc(BRAND_COLOR))
    page = page.replace("__BRAND_LOGO__", BRAND_LOGO)  # raw HTML by design: it is an element
    return page


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def destinations() -> list[str]:
    return [ARTIFACT] + [os.path.join(NGINX, r, "support-portal.html") for r in SERVED_ROOTS]


def main() -> int:
    ap = argparse.ArgumentParser()
    g = ap.add_mutually_exclusive_group(required=True)
    g.add_argument("--render", action="store_true")
    g.add_argument("--check", action="store_true")
    g.add_argument("--publish", action="store_true")
    ap.add_argument("--quiet", action="store_true")
    a = ap.parse_args()

    if not os.path.isfile(TEMPLATE):
        print(f"MISSING template {TEMPLATE}", file=sys.stderr)
        return 2
    want = render().encode("utf-8")
    want_sha = sha(want)

    if a.render:
        sys.stdout.write(want.decode("utf-8"))
        return 0

    rc = 0
    rows = []
    for dest in destinations():
        if not os.path.isfile(dest):
            rows.append(("MISSING", dest, "-", want_sha[:12]))
            rc = 1
            continue
        cur = open(dest, "rb").read()
        same = cur == want
        rows.append(("ok" if same else "STALE", dest, sha(cur)[:12], want_sha[:12]))
        if not same:
            rc = 1

    if a.check:
        for state, dest, got, exp in rows:
            print(f"  {state:<7} {dest}  served={got} rendered={exp}")
        print(f"render --check: {'clean' if rc == 0 else 'DRIFT'} "
              f"({len(rows)} destination(s), template sha {want_sha[:12]})")
        return rc

    # --publish: write every destination from the template, keeping the replaced bytes outside every
    # served root first (a rollback copy inside a served root answers 200 with stale bytes).
    for dest in destinations():
        os.makedirs(os.path.dirname(dest), exist_ok=True)
        if os.path.isfile(dest):
            cur = open(dest, "rb").read()
            if cur != want:
                bak = f"/opt/swift/backups/webroot-bak/{os.path.relpath(dest, NGINX)}"
                os.makedirs(os.path.dirname(bak), mode=0o700, exist_ok=True)
                shutil.copy2(dest, bak)
                os.chmod(bak, 0o600)
                if not a.quiet:
                    print(f"  rollback -> {bak}")
        with open(dest, "wb") as fh:
            fh.write(want)
        os.chmod(dest, 0o644)

    # Parity is asserted, not assumed: every destination must now hash to the render.
    bad = [d for d in destinations()
           if not os.path.isfile(d) or sha(open(d, "rb").read()) != want_sha]
    for d in destinations():
        got = sha(open(d, "rb").read())[:12] if os.path.isfile(d) else "-"
        if not a.quiet:
            print(f"  published {d}  {got}")
    if bad:
        print(f"FAIL: {len(bad)} destination(s) do not match the render", file=sys.stderr)
        return 1
    print(f"render --publish: {len(destinations())} destination(s) == template render "
          f"(sha256 {want_sha[:12]})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
