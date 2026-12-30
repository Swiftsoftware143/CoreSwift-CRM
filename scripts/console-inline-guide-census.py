#!/usr/bin/env python3
"""console-inline-guide-census — every console screen must carry its own on-screen guide.

Kanban t_4c2c59c7 (David, 2026-12-02): "the guides are supposed to be updated, especially the INLINE
guide so users will know how to use each feature on the actual screen when they're there."

The console is ONE page (`www-app/coreswift/index.html`) whose sidebar entries switch a tab in JS
without moving the path or the hash, so `switchTab()` calls `window.inlineGuidePage(tabId)` and the
floating guide panel looks the tab id up in `window.appGuidePages`. A screen with no entry in that
map shows no guide at all, however good the site guide is.

This instrument therefore compares the DEFINITION of the sidebar (MENU / SETTINGS_MENU / ADMIN_MENU /
BOTTOM_MENU, read from the SERVED bytes) against the KEYS of `appGuidePages` (also read from the
served bytes, evaluated in node so a nested object literal cannot fool a regex). It prints, per
screen, the guide's title, its first sentence and how many actions it names — the text a person
reads on that screen — and fails when any screen has no entry.

    python3 scripts/console-inline-guide-census.py                        # served console
    python3 scripts/console-inline-guide-census.py --url file:///...      # a local copy
    python3 scripts/console-inline-guide-census.py --json
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
import urllib.request

DEFAULT_URL = "https://app.coreswiftcrm.com/"


def fetch(url: str) -> str:
    if url.startswith("file://"):
        with open(url[7:], encoding="utf-8", errors="replace") as fh:
            return fh.read()
    req = urllib.request.Request(url, headers={"User-Agent": "coreswift-guide-census/1"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.read().decode("utf-8", "replace")


def module_sources(url: str, html: str) -> str:
    """Every same-origin <script src> the shell loads, fetched in load order.

    Kanban t_19b1ae8a: the console is no longer one file. The sidebar (MENU/SETTINGS_MENU/
    ADMIN_MENU/BOTTOM_MENU) and `window.appGuidePages` now live in `modules/*.js`, so reading
    the shell alone finds ZERO screens and reports a green "0 missing" — the exact false pass
    this instrument exists to prevent. Read the shell AND every script it loads, in load order,
    exactly as the browser does.
    """
    import os
    from urllib.parse import urljoin, urlparse

    out = []
    for src in re.findall(r'<script[^>]*\bsrc=["\']([^"\']+)["\'][^>]*>', html):
        if src.startswith(("http://", "https://")) and urlparse(src).netloc != urlparse(url).netloc:
            continue
        try:
            if url.startswith("file://") or os.path.exists(url):
                base = url[7:] if url.startswith("file://") else url
                path = os.path.join(os.path.dirname(base), src.split("?", 1)[0].lstrip("/"))
                with open(path, encoding="utf-8", errors="replace") as fh:
                    out.append(fh.read())
            else:
                out.append(fetch(urljoin(url, src)))
        except Exception as exc:  # noqa: BLE001 - name the file, never silently skip
            raise SystemExit("could not read module %s: %s" % (src, exc))
    return "\n".join(out)


def array_block(src: str, name: str) -> str:
    """The text of `const <name> = [ ... ]`, bracket-matched (a regex stops at the first `]`)."""
    m = re.search(r"const %s\s*=\s*\[" % re.escape(name), src)
    if not m:
        return ""
    i = src.index("[", m.start())
    depth = 0
    for j in range(i, len(src)):
        if src[j] == "[":
            depth += 1
        elif src[j] == "]":
            depth -= 1
            if depth == 0:
                return src[i:j + 1]
    return ""


def nav_ids(src: str) -> list[str]:
    """Every screen the sidebar can open, in menu order, deduplicated."""
    ids: list[str] = []
    for name in ("MENU", "SETTINGS_MENU", "ADMIN_MENU", "BOTTOM_MENU"):
        # BOTH quote styles: the SERVED console is minified and its menu ids are double-quoted
        # (`{id:"bids",...}`), so a single-quote-only pattern found ZERO screens and reported a
        # green "0 missing" — the false pass this instrument exists to prevent.
        for raw in re.findall(r"""id:\s*['"]([a-zA-Z0-9_\-]+)['"]""", array_block(src, name)):
            if raw not in ids:
                ids.append(raw)
    return ids


def guide_map(src: str) -> dict:
    """`window.appGuidePages`, evaluated in node so the object is parsed, not pattern-matched."""
    # The ASSIGNMENT, not the first mention: a module comment may say
    # "window.appGuidePages['growth'] below" (measured in the split console), and starting there
    # fed node a comment fragment.
    m = re.search(r"window\.appGuidePages\s*=\s*\{", src)
    if not m:
        return {}
    i = m.start()
    j = src.find("\n};", i)
    if j > 0:
        block = src[i:j + 3]
    else:
        # A MINIFIED guide (guide.min.js is ONE line) carries no newline before its closing brace,
        # so the old `\n};` search answered -1 and the block became a 200 KB prefix cut in the
        # middle of the object — node could not evaluate it and the census died with
        # "could not evaluate appGuidePages" instead of reading the map. Bracket-match instead,
        # skipping string literals so a "{{merge_field}}" in the copy cannot close the object.
        start = src.index("{", i)
        depth = 0
        quote = ""
        k = start
        end = len(src)
        while k < len(src):
            ch = src[k]
            if quote:
                if ch == "\\":
                    k += 1
                elif ch == quote:
                    quote = ""
            elif ch in ("'", '"', "`"):
                quote = ch
            elif ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    end = k + 1
                    break
            k += 1
        block = src[i:end]
    with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False) as fh:
        fh.write("global.window={};" + block + ";console.log(JSON.stringify(window.appGuidePages));")
        path = fh.name
    out = subprocess.run(["node", path], capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit(f"could not evaluate appGuidePages: {out.stderr.strip()[:400]}")
    return json.loads(out.stdout)


def first_sentence(text: str) -> str:
    text = re.sub(r"\s+", " ", (text or "").strip())
    m = re.match(r"(.+?[.!?])(\s|$)", text)
    return (m.group(1) if m else text)[:190]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", default=DEFAULT_URL)
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--show", type=int, default=0, help="print the full text for the first N screens")
    args = ap.parse_args()

    html = fetch(args.url)
    mods = module_sources(args.url, html)
    # The shell keeps the router and menus; the modules keep the guide text. Read the shell
    # INLINE scripts plus every module as one source, so a guide moved into a module is found.
    shell_js = "\n".join(re.findall(r"<script(?![^>]*\bsrc=)[^>]*>(.*?)</script>", html, re.S))
    src = html + "\n" + shell_js + "\n" + mods
    screens = nav_ids(src)
    guides = guide_map(mods if "window.appGuidePages" in mods else src)

    rows = []
    for sid in screens:
        g = guides.get(sid)
        rows.append({
            "screen": sid,
            "title": (g or {}).get("title", ""),
            "first_sentence": first_sentence((g or {}).get("desc", "")),
            "actions": len((g or {}).get("actions") or []),
            "needs": len((g or {}).get("requires") or []),
            "present": bool(g),
        })

    missing = [r["screen"] for r in rows if not r["present"]]
    if args.json:
        print(json.dumps({
            "url": args.url,
            "screens": len(rows),
            "with_guide": len(rows) - len(missing),
            "missing": missing,
            "rows": rows,
        }, indent=2))
        return 0 if not missing else 1

    print(f"served console: {args.url}  ({len(src):,} bytes)")
    print(f"screens in the sidebar: {len(rows)}    with an inline guide: {len(rows) - len(missing)}"
          f"    without: {len(missing)}")
    print()
    width = max(len(r["screen"]) for r in rows) if rows else 10
    for r in rows:
        mark = "present" if r["present"] else "ABSENT "
        print(f"  {mark}  {r['screen']:<{width}}  {r['title'] or '—':<22}  "
              f"{r['first_sentence'] or '—'}")
    if args.show:
        print()
        for r in rows[:args.show]:
            g = guides.get(r["screen"]) or {}
            print(f"— {r['screen']}: {g.get('title')}")
            print(f"  {g.get('desc')}")
    if missing:
        print("\nMISSING:", ", ".join(missing))
        return 1
    print("\nEvery sidebar screen answers with its own guide text.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
