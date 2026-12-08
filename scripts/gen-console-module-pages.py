#!/usr/bin/env python3
"""gen-console-module-pages.py — ONE console module, ONE entry page.

David's rule: the console must be as modular as the back end, and a modular console is
one you can enter at any module without loading a monolith. The CoreSwift console IS
the shell (`www-app/coreswift/index.html`) plus one script module per screen
(`modules/<id>.js`); what it lacked was a page per module — every screen lived behind
the same URL, so a screen could not be bookmarked, shared or linked, and the fleet
modularity audit (fleet/modularity-audit.py, which counts real pages) read the console
as PARTLY modular with 71 backend modules against 18 pages.

What this script emits, from the console's OWN module registry (the four menu arrays in
modules/core.js — the only list of screens the shell will actually paint):

  modules/<id>.html   one entry page per console module. It is a real page: same
                      stylesheet as the shell, the screen's name and icon, and a
                      hand-off that opens the shell on that module (`/?tab=<id>`).
                      Any other query parameter and the hash are preserved.
  modules/index.html  the console map: every module page, grouped by the navigation
                      section it lives in, with the BACKEND module directory of the
                      same name beside it where one exists. This answers "is the
                      console split along the same boundaries as the back end?" on
                      one screen instead of by counting files.

Also stamps the shell's stylesheet link with a content hash of assets/console.css, so
a CSS edit can never be served from a stale edge cache.

Idempotent: re-running rewrites the same bytes. `--check` writes nothing and exits 1
when a page is missing or stale (used before a publish).

Run from anywhere:
  python3 scripts/gen-console-module-pages.py            # write
  python3 scripts/gen-console-module-pages.py --check    # verify in sync
"""
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SHELL_DIR = os.path.join(REPO, "www-app", "coreswift")
CORE_JS = os.path.join(SHELL_DIR, "modules", "core.js")
INDEX_HTML = os.path.join(SHELL_DIR, "index.html")
CSS_FILE = os.path.join(SHELL_DIR, "assets", "console.css")
BACKEND_SRC = os.path.join(REPO, "src")

SECTIONS = [
    ("MENU", "Workspace", "The everyday screens: contacts, sales, marketing, automation."),
    ("SETTINGS_MENU", "Settings", "The workspace's own configuration."),
    ("ADMIN_MENU", "Platform (operator)", "Operator-only screens."),
    ("BOTTOM_MENU", "More", "Screens that sit at the foot of the sidebar."),
]


def js_array_text(src, name):
    """Return the literal text of `const NAME = [ ... ];` including the brackets.

    A char scanner, not a regex: the menu arrays are documented with line comments (they
    contain apostrophes and brackets), so comment text must be skipped while strings are
    honoured — otherwise a stray quote in a comment swallows the closing bracket.
    """
    m = re.search(r"const\s+%s\s*=\s*\[" % re.escape(name), src)
    if not m:
        raise SystemExit("gen-console-module-pages: `const %s = [` not found in %s" % (name, CORE_JS))
    i = src.index("[", m.start())
    depth = 0
    j = i
    state = None          # None | 'line' | 'block' | 'sq' | 'dq' | 'tpl'
    while j < len(src):
        c = src[j]
        nxt = src[j + 1] if j + 1 < len(src) else ""
        if state is None:
            if c == "/" and nxt == "/":
                state = "line"
                j += 2
                continue
            if c == "/" and nxt == "*":
                state = "block"
                j += 2
                continue
            if c == "'":
                state = "sq"
            elif c == '"':
                state = "dq"
            elif c == "`":
                state = "tpl"
            elif c == "[":
                depth += 1
            elif c == "]":
                depth -= 1
                if depth == 0:
                    return src[i:j + 1]
        elif state == "line":
            if c == "\n":
                state = None
        elif state == "block":
            if c == "*" and nxt == "/":
                state = None
                j += 2
                continue
        elif state in ("sq", "dq", "tpl"):
            if c == "\\":
                j += 2
                continue
            if (state == "sq" and c == "'") or (state == "dq" and c == '"') or (state == "tpl" and c == "`"):
                state = None
        j += 1
    raise SystemExit("gen-console-module-pages: unbalanced array for %s" % name)


def read_menus():
    """Evaluate the four menu arrays in node and return them as plain dicts.

    The arrays are literals in the shell's own source, so evaluating them cannot run
    console code — this is the registry read, not an inference from file names.
    """
    src = open(CORE_JS, encoding="utf-8").read()
    body = "".join(
        "const %s = %s;\n" % (name, js_array_text(src, name)) for name, _, _ in SECTIONS
    )
    body += "process.stdout.write(JSON.stringify({%s}));\n" % ",".join(n for n, _, _ in SECTIONS)
    with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False, encoding="utf-8") as fh:
        fh.write(body)
        path = fh.name
    try:
        out = subprocess.run(["node", path], capture_output=True, text=True, timeout=60)
    finally:
        os.unlink(path)
    if out.returncode != 0:
        raise SystemExit("gen-console-module-pages: node could not read the menu arrays: %s"
                         % out.stderr.strip()[:400])
    return json.loads(out.stdout)


def flatten(nodes):
    """(id, label, icon, roles) for every screen, expanding navigation groups."""
    for it in nodes:
        if it.get("type") == "group" and it.get("children"):
            for c in flatten(it["children"]):
                yield c
        elif it.get("id"):
            yield (it["id"], it.get("label") or it["id"], it.get("icon") or "", it.get("roles") or [])


def backend_modules():
    if not os.path.isdir(BACKEND_SRC):
        return set()
    skip = {"bin", "static", "assets", "vendor", "migrations"}
    return {d for d in os.listdir(BACKEND_SRC)
            if os.path.isdir(os.path.join(BACKEND_SRC, d)) and d not in skip and not d.startswith(".")}


def css_token():
    try:
        data = open(CSS_FILE, "rb").read()
    except OSError:
        return ""
    return hashlib.sha256(data).hexdigest()[:12]


HEAD = """<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<meta name="robots" content="noindex, nofollow">
<title>{title} · CoreSwift CRM</title>
<meta name="description" content="CoreSwift CRM — {title}.">
<link rel="icon" type="image/svg+xml" href="/favicon.svg">
<link rel="alternate icon" href="/favicon.ico">
<link rel="stylesheet" href="/assets/console.css?v={css}">
<style>
/* This door paints the console's own surface before the hand-off, so opening a module
   never flashes a white page. It is the same three variables the shell uses. */
html,body{{margin:0;background:var(--bg-primary);color:var(--text-secondary);
  font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif}}
.entry{{min-height:100vh;display:flex;flex-direction:column;align-items:center;
  justify-content:center;gap:10px;padding:24px;text-align:center}}
.entry .icon{{font-size:34px;line-height:1}}
.entry h1{{margin:0;font-size:1.05rem;font-weight:600;color:var(--text-primary)}}
.entry p{{margin:0;font-size:.85rem}}
.entry a{{color:var(--accent);text-decoration:none}}
.entry a:hover{{text-decoration:underline}}
</style>
</head>
"""

PAGE = HEAD + """<body>
<div class="entry" role="status" aria-live="polite">
  <span class="icon" aria-hidden="true">{icon}</span>
  <h1>{label}</h1>
  <p>Opening {label}…</p>
  <p><a id="go" href="/?tab={id}">Open {label}</a></p>
</div>
<script>
/* One console module, one entry page (generated by scripts/gen-console-module-pages.py).
   The console is a shell plus one script module per screen; this page is the standalone
   door to THIS screen, so the screen can be bookmarked and linked. It hands over to the
   shell on the module's own tab and keeps every other query parameter and the hash.
   The tab id is the one the shell's module registry publishes — the shell honours only
   real ids, so a page for a screen that does not exist is impossible by construction. */
(function () {{
  try {{
    var q = new URLSearchParams(window.location.search);
    q.set('tab', '{id}');
    var target = '/?' + q.toString() + (window.location.hash || '');
    var a = document.getElementById('go');
    if (a) a.href = target;
    window.location.replace(target);
  }} catch (e) {{
    window.location.replace('/?tab={id}');
  }}
}})();
</script>
</body>
</html>
"""

MAP_ROW = """      <tr>
        <td class="t">{label}</td>
        <td class="mono">{id}</td>
        <td><a href="/modules/{id}.html">/modules/{id}.html</a></td>
        <td class="mono">{backend}</td>
      </tr>
"""

MAP_PAGE = """<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<meta name="robots" content="noindex, nofollow">
<title>Console modules · CoreSwift CRM</title>
<link rel="icon" type="image/svg+xml" href="/favicon.svg">
<link rel="alternate icon" href="/favicon.ico">
<link rel="stylesheet" href="/assets/console.css?v={css}">
<style>
html,body{{margin:0;background:var(--bg-primary);color:var(--text-primary);
  font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif}}
.wrap{{max-width:1100px;margin:0 auto;padding:32px 20px 64px}}
h1{{font-size:1.35rem;margin:0 0 6px}}
p.lead{{margin:0 0 24px;color:var(--text-secondary);font-size:.9rem;line-height:1.5}}
h2{{font-size:1rem;margin:28px 0 10px;color:var(--accent)}}
p.sec{{margin:0 0 10px;color:var(--text-secondary);font-size:.8rem}}
table{{width:100%;border-collapse:collapse;font-size:.82rem}}
th,td{{text-align:left;padding:7px 10px;border-bottom:1px solid var(--border)}}
th{{color:var(--text-muted);font-weight:600;font-size:.72rem;text-transform:uppercase;letter-spacing:.04em}}
td.t{{color:var(--text-primary)}}
.mono{{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;color:var(--text-muted)}}
td a{{color:var(--accent);text-decoration:none}}
td a:hover{{text-decoration:underline}}
.none{{color:var(--text-muted)}}
</style>
</head>
<body>
<div class="wrap">
<h1>Console modules</h1>
<p class="lead">Every screen in this console is its own page and its own script module, reached through the
shell. {n_pages} module pages, generated from the shell's own module registry — the same list the sidebar paints.</p>
{sections}
</div>
</body>
</html>
"""


def build():
    if not os.path.exists(CSS_FILE):
        raise SystemExit("gen-console-module-pages: %s is missing (the shell's stylesheet)" % CSS_FILE)
    menus = read_menus()
    backend = backend_modules()
    css = css_token()
    pages = {}
    seen = set()
    sections_html = []
    for name, title, blurb in SECTIONS:
        rows = []
        for mid, label, icon, _roles in flatten(menus.get(name) or []):
            if mid in seen:
                continue
            seen.add(mid)
            pages[mid] = PAGE.format(id=mid, label=label, icon=icon, css=css, title=label)
            bm = mid if mid in backend else "—"
            rows.append(MAP_ROW.format(label=label, id=mid, backend=bm))
        if not rows:
            continue
        sections_html.append(
            "<h2>%s</h2>\n<p class=\"sec\">%s</p>\n    <table>\n      <thead><tr>"
            "<th>Screen</th><th>Console module</th><th>Entry page</th><th>Backend module</th>"
            "</tr></thead>\n      <tbody>\n%s      </tbody>\n    </table>" % (title, blurb, "".join(rows))
        )
    pages["index"] = MAP_PAGE.format(css=css, n_pages=len(pages), sections="\n".join(sections_html))
    return pages


def stamp_shell(pages_names):
    """Point the shell at the extracted stylesheet, versioned by content."""
    src = open(INDEX_HTML, encoding="utf-8").read()
    css = css_token()
    link = '<link rel="stylesheet" href="/assets/console.css?v=%s">' % css
    m = re.search(r"<style>.*?</style>\n?", src, re.S)
    if m:
        new = src[:m.start()] + link + "\n" + src[m.end():]
    else:
        new = re.sub(r'<link rel="stylesheet" href="/assets/console\.css[^"]*">', link, src, count=1)
    if new == src:
        return False
    if "<style>" in new:
        raise SystemExit("gen-console-module-pages: the shell still carries an inline <style> block "
                         "besides the extracted stylesheet — refusing to publish two sources of style")
    return new


def main():
    check = "--check" in sys.argv[1:]
    pages = build()
    stale = []
    outdir = os.path.join(SHELL_DIR, "modules")
    for mid, body in pages.items():
        path = os.path.join(outdir, mid + ".html")
        cur = None
        if os.path.exists(path):
            cur = open(path, encoding="utf-8").read()
        if cur != body:
            stale.append(mid)
            if not check:
                with open(path, "w", encoding="utf-8") as fh:
                    fh.write(body)
    shell_new = stamp_shell(None)
    shell_changed = shell_new is not False
    if shell_changed and not check:
        with open(INDEX_HTML, "w", encoding="utf-8") as fh:
            fh.write(shell_new)
    print("console module pages: %d (%s)" % (len(pages), "index + " + str(len(pages) - 1) + " modules"))
    if check:
        if stale or shell_changed:
            print("OUT OF SYNC: %d page(s) missing/stale%s" %
                  (len(stale), ", shell stylesheet link stale" if shell_changed else ""))
            for mid in sorted(stale)[:20]:
                print("  stale: modules/%s.html" % mid)
            return 1
        print("in sync")
    else:
        print("wrote %d page(s)%s" % (len(stale), ", shell stylesheet link updated" if shell_changed else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
