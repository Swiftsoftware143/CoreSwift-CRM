#!/usr/bin/env python3
"""dead-surface-census — which mounted routes no screen, no MCP tool and no doc names, and
which console calls name a route the app does not mount.

Kanban t_30a87823 (David 2026-12-28): "no dead code — every endpoint ships CONNECTED:
reachable from a console screen, callable through the API, exposed as an MCP tool, and named
in the inline guide. Nothing is left wired to nothing."

Inputs, all authoritative (never a regex over the Rust router for the route set):
  * /tmp/mounted-routes.txt — dumped by `cargo test --bin crm-swift dump_mounted_routes`.
    The NESTS rows in src/auth/route_policy.rs are resolved on top of it because a console
    builder that DELEGATES (`routes().layer(..)`) holds no `.route("..")` literal, so the
    dump misses those mounts (measured: 63 console-alias paths).
  * the SERVED console bytes: /opt/swift/nginx/www-admin/coreswift and
    /opt/swift/nginx/www-app/coreswift (repo twin with --repo).
  * src/mcp_door/*.rs — every `forward(.., "PATH")` a NAMED MCP tool re-issues (the generic
    `coreswift_api` tool forwards any path and is NOT a named door).
  * www-app/coreswift/api-docs.json — the OpenAPI page the app publishes.

Two directions:
  1. FORWARD — a mounted route that no console call, no named MCP tool and no published doc
     names: the dead candidates (wire, or delete, or name the reason).
  2. REVERSE — a console call whose path matches NO mounted route: a control wired to an
     endpoint that does not exist (the same defect from the other side).

    python3 scripts/dead-surface-census.py
    python3 scripts/dead-surface-census.py --json out.json --full
"""
from __future__ import annotations

import argparse
import glob
import json
import os
import re
import sys

BASE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ROUTES = "/tmp/mounted-routes.txt"
SERVED = [
    "/opt/swift/nginx/www-admin/coreswift",
    "/opt/swift/nginx/www-app/coreswift",
]
REPO_ROOTS = [
    os.path.join(BASE, "www-admin"),
    os.path.join(BASE, "www-app", "coreswift"),
    os.path.join(BASE, "public"),
]

BLOCK_COMMENT = re.compile(r"/\*.*?\*/", re.S)
LINE_COMMENT = re.compile(r"(?<![:\"'`\\])//[^\n]*")
HTML_COMMENT = re.compile(r"<!--.*?-->", re.S)


def strip_comments(text: str) -> str:
    text = HTML_COMMENT.sub(" ", text)
    text = BLOCK_COMMENT.sub(" ", text)
    text = LINE_COMMENT.sub(" ", text)
    return text


def corpus(roots: list[str]) -> list[tuple[str, str]]:
    out: list[tuple[str, str]] = []
    for root in roots:
        if not os.path.isdir(root):
            continue
        for path in sorted(glob.glob(os.path.join(root, "**", "*"), recursive=True)):
            if not os.path.isfile(path):
                continue
            if os.path.splitext(path)[1] not in (".js", ".html", ".cjs"):
                continue
            if os.path.basename(path).endswith(".min.js"):
                continue  # readable twin carries the same calls
            try:
                out.append((path, strip_comments(open(path, errors="replace").read())))
            except OSError:
                continue
    return out


# strong = a call site; weak = a bare literal somewhere in the page text. The console reaches the
# API through more than `API.*`: `dmCall(method, path)` is the tenant console's own helper,
# `bkCall(method, path)` builds `/api/booking` + path on top of it, `whCall` is the webhooks tab's.
# Missing them made 25 live booking screens read as "the console calls nothing" (2026-12-30).
CALL_PATTERNS = [
    (True, re.compile(r"API\.(?:get|post|put|patch|del|delete|request)\(\s*([`'\"])([^`'\"]*)\1", re.S), "/api"),
    # API.call('POST', '/admin/stop-impersonation') — the console's method-explicit form
    (True, re.compile(r"API\.call\(\s*[`'\"][A-Z]+[`'\"]\s*,\s*([`'\"])([^`'\"]*)\1", re.S), "/api"),
    (True, re.compile(r"fetch\(\s*([`'\"])/api/([^`'\"]*)\1", re.S), "/api"),
    (True, re.compile(r"(?:href|src|action)\s*=\s*[`'\"]/api/([^`'\"]*)[`'\"]", re.S), "/api"),
    (True, re.compile(r"bkCall\(\s*[`'\"][A-Z]+[`'\"]\s*,\s*([`'\"])([^`'\"]*)\1", re.S), "/api/booking"),
    (True, re.compile(r"dmCall\(\s*[`'\"][A-Z]+[`'\"]\s*,\s*([`'\"])([^`'\"]*)\1", re.S), "/api"),
    (True, re.compile(r"whCall\(\s*[`'\"][A-Z]+[`'\"]\s*,\s*([`'\"])([^`'\"]*)\1", re.S), "/api"),
    (False, re.compile(r"([`'\"])/api/([^`'\"]*)\1", re.S), "/api"),
]

ALLOWLISTS = {
    "key": ["API_KEY_ROUTES", "READ_ONLY_KEY_ROUTES", "DUAL_CREDENTIAL_ROUTES"],
    "public": ["PUBLIC_ROUTES"],
    "internal": ["INTERNAL_ROUTES"],
    "selfauth": ["SELF_AUTHENTICATING_ROUTES"],
}


def allowlist_paths(name: str) -> set[str]:
    """The paths an entry in one of route_policy.rs's allowlists names (method tuples included)."""
    src = open(os.path.join(BASE, "src", "auth", "route_policy.rs"), errors="replace").read()
    i = src.find("pub const %s:" % name)
    if i < 0:
        return set()
    j = src.find("\n];", i)
    body = src[i:j] if j > 0 else src[i:]
    return {
        m.group(1).rstrip("/") or "/"
        for m in re.finditer(r'"(/[A-Za-z0-9_/:{}.\-*]*)"', body)
    }

BAD = re.compile(r"[\s<>\\{}()\[\],;]")


def norm_call(raw: str) -> str:
    p = raw.split("?")[0].split("#")[0].strip()
    p = re.sub(r"\$\{[^}]*\}", ":p", p)
    p = re.sub(r"'\s*\+\s*[A-Za-z_$.]+\s*\+\s*'", "/:p/", p)
    p = re.sub(r"'\s*\+\s*[A-Za-z_$.]+$", "", p)  # trailing concat: a prefix build
    p = re.sub(r"/{2,}", "/", p)
    if not p.startswith("/"):
        p = "/" + p
    return p.rstrip("/") or "/"


def console_calls(files: list[tuple[str, str]]) -> dict[str, dict]:
    calls: dict[str, dict] = {}
    for fname, text in files:
        for strong, rx, base in CALL_PATTERNS:
            for m in rx.finditer(text):
                raw = m.group(rx.groups)
                if raw is None or BAD.search(raw):
                    continue
                if raw.startswith("api/"):
                    raw = raw[4:]
                p = base + norm_call(raw)
                if p in ("/api/", "/api"):
                    continue
                rec = calls.setdefault(p, {"n": 0, "strong": False, "files": set()})
                rec["n"] += 1
                rec["strong"] = rec["strong"] or strong
                rec["files"].add(os.path.basename(fname))
    return calls


def match_route(pattern: str, path: str) -> str | None:
    """Does `pattern` (params `:id`, `{id}`, wildcard `*rest`) answer `path`?

    `full` = the whole path is named by the pattern. `prefix` = the pattern names a longer path and
    the caller passed only its first segments (the console building the rest at run time:
    `fetch('/api/public/booking' + path)`), which is wiring, not proof of the leaf.

    Both sides may carry a placeholder: a route's `:id` answers a console call normalised to `:p`,
    and an allowlist wildcard `*rest` answers a whole subtree.
    """
    t = pattern.split("/")
    c = path.split("/")
    for i, seg in enumerate(t):
        if seg.startswith("*"):
            return "full"
        if i >= len(c):
            return "prefix"
        if seg.startswith(":") or seg.startswith("{"):
            continue
        if c[i].startswith(":") or c[i].startswith("{") or c[i].startswith("*"):
            continue
        if c[i] != seg:
            return None
    return "full" if len(c) == len(t) else None


# `forward(st, ctx, "POST", "lists", body)` / `forward_destructive(st, ctx, "DELETE", "tags/{id}")`
# / `forward_get(st, ctx, "v1/call-list/today")` — the read helper carries NO method argument, so a
# pattern that insists on one misses every read tool's path.
MCP_FORWARDS = [
    re.compile(
        r"forward(?:_destructive)?\(\s*[^,()]*,\s*[^,()]*,\s*\"(?:GET|POST|PUT|PATCH|DELETE)\",\s*"
        r"(?:&format!\(\s*)?\"([^\"]+)\"",
        re.S,
    ),
    re.compile(
        r"forward_get\(\s*[^,()]*,\s*[^,()]*,\s*(?:&format!\(\s*)?\"([^\"]+)\"", re.S
    ),
]


def mcp_paths() -> set[str]:
    out: set[str] = set()
    for f in glob.glob(os.path.join(BASE, "src", "mcp_door", "*.rs")):
        src = open(f, errors="replace").read()
        for rx in MCP_FORWARDS:
            for m in rx.finditer(src):
                p = m.group(1).split("?")[0].strip("/")
                if p:
                    out.add("/api/" + p)
    return out


def doc_paths() -> set[str]:
    out: set[str] = set()
    f = os.path.join(BASE, "www-app", "coreswift", "api-docs.json")
    if os.path.exists(f):
        try:
            for p in json.load(open(f)).get("paths", {}):
                out.add(p.rstrip("/"))
        except Exception:
            pass
    return out


NEST_ROW = re.compile(
    r'prefix:\s*"([^"]*)",\s*src:\s*include_str!\("([^"]+)"\),\s*func:\s*"([^"]+)"', re.S
)


def _fn_body(text: str, name: str) -> str:
    i = text.find("\nfn %s(" % name)
    if i < 0:
        i = text.find("\npub fn %s(" % name)
    if i < 0:
        return ""
    open_i = text.find("{", i)
    if open_i < 0:
        return ""
    close = text.find("\n}", open_i)
    return text[open_i : close if close >= 0 else len(text)]


def _literals(body: str) -> list[str]:
    out: list[str] = []
    i = 0
    while True:
        j = body.find(".route(", i)
        if j < 0:
            break
        k = j + 7
        while k < len(body) and body[k].isspace():
            k += 1
        if k < len(body) and body[k] == '"':
            e = body.find('"', k + 1)
            if e > k:
                out.append(body[k + 1 : e])
                i = e
                continue
        i = j + 7
    return out


def _deep(text: str, func: str, seen: list[str]) -> list[str]:
    """A console router that DELEGATES (`routes().layer(..)`) holds no literal of its own: follow it."""
    if func in seen or len(seen) > 6:
        return []
    seen = seen + [func]
    body = _fn_body(text, func)
    lits = _literals(body)
    if lits:
        return lits
    out: list[str] = []
    for m in re.finditer(r"([A-Za-z_][A-Za-z0-9_]*)\s*\(", body):
        name = m.group(1)
        if name == func:
            continue
        if ("\nfn %s(" % name) in text or ("\npub fn %s(" % name) in text:
            out.extend(_deep(text, name, seen))
    return out


def nest_routes() -> list[str]:
    """Every route the NESTS table mounts, with delegating builders resolved.

    `mounted_routes()` reads literals out of each nest's builder function; a builder that returns
    `routes().layer(..)` has none, so the console alias of a key-nest family (e.g. `/api/invoices`
    beside `/api/v1/invoices`) is mounted but absent from the dump.
    """
    pol = open(os.path.join(BASE, "src", "auth", "route_policy.rs"), errors="replace").read()
    auth = os.path.join(BASE, "src", "auth")
    out: list[str] = []
    for prefix, src_rel, func in NEST_ROW.findall(pol):
        path = os.path.normpath(os.path.join(auth, src_rel))
        if not os.path.exists(path):
            continue
        text = open(path, errors="replace").read()
        for p in _deep(text, func, []):
            out.append(prefix + ("" if p == "/" else p))
    return out


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--routes", default=ROUTES)
    ap.add_argument("--json", dest="json_out")
    ap.add_argument("--full", action="store_true")
    ap.add_argument("--repo", action="store_true", help="measure the repo twin instead of served bytes")
    args = ap.parse_args()

    if not os.path.exists(args.routes):
        print("no route dump — run: cargo test --bin crm-swift dump_mounted_routes")
        return 1
    dumped = {l.strip() for l in open(args.routes) if l.strip()}
    resolved = sorted(dumped | set(nest_routes()))
    missed = sorted(set(resolved) - dumped)
    api = [r for r in resolved if r.startswith("/api")]

    files = corpus(REPO_ROOTS if args.repo else SERVED)
    calls = console_calls(files)
    mcp = mcp_paths()
    docs = doc_paths()
    policy: dict[str, set[str]] = {}
    for kind, names in ALLOWLISTS.items():
        pool: set[str] = set()
        for n in names:
            pool |= allowlist_paths(n)
        policy[kind] = pool

    ORDER = [
        ("console", "reached by a console call"),
        ("console-prefix", "reached only as a path prefix the console builds on"),
        ("mcp", "named MCP tool"),
        ("docs", "published API docs page"),
        ("key", "issued-API-key allowlist"),
        ("public", "anonymous public surface"),
        ("internal", "sibling-app internal surface"),
        ("selfauth", "self-authenticating door"),
        ("none", "NO caller, NO tool, NO doc, NO allowlist"),
    ]

    def verdict(r: str) -> str:
        if any(match_route(r, c) == "full" for c in calls):
            return "console"
        if any(match_route(r, c) == "prefix" for c in calls):
            return "console-prefix"
        if any(match_route(p, r) == "full" for p in mcp):
            return "mcp"
        if any(match_route(p, r) == "full" for p in docs):
            return "docs"
        for kind in ("key", "public", "internal", "selfauth"):
            if any(match_route(p, r) == "full" for p in policy[kind]):
                return kind
        return "none"

    verdicts = {r: verdict(r) for r in api}
    by: dict[str, list[str]] = {k: [] for k, _ in ORDER}
    for r, v in verdicts.items():
        by[v].append(r)

    # REVERSE: a call no mounted route answers (neither full nor as a prefix)
    ghosts = []
    for c in sorted(calls):
        if not any(match_route(r, c) for r in api):
            ghosts.append((c, calls[c]["n"], calls[c]["strong"], sorted(calls[c]["files"])))

    print(f"corpus: {len(files)} files from {'repo twin' if args.repo else 'served roots'}")
    print(f"mounted routes: {len(resolved)} total / {len(api)} on /api")
    print(f"  the Rust dump misses {len(missed)} of them (delegating console builders)")
    for k, label in ORDER:
        print(f"  {label:58s}: {len(by[k])}")
    print(f"  console calls with no route    : {len(ghosts)}")
    print(f"  distinct console call paths    : {len(calls)}")
    print(f"  named MCP tool paths           : {len(mcp)}")

    if ghosts:
        print("\nREVERSE — console call with no mounted route (CALL = a real call site, text = a mention):")
        for c, n, strong, fs in ghosts:
            print(f"  {'CALL' if strong else 'text'} {c}  x{n}  [{', '.join(fs[:3])}]")
    print("\nFORWARD — no caller, no tool, no doc:")
    for r in by["none"]:
        print("  ", r)
    if args.full:
        print("\nprefix-only:")
        for r in by["console-prefix"]:
            print("  ", r)

    if args.json_out:
        json.dump(
            {
                "routes_total": len(resolved),
                "api_routes": len(api),
                "dump_missed": missed,
                "verdicts": verdicts,
                "console_ghosts": [
                    {"path": c, "n": n, "call_site": s, "files": f} for c, n, s, f in ghosts
                ],
                "named_mcp_paths": sorted(mcp),
                "allowlists": {k: sorted(v) for k, v in policy.items()},
                "doc_paths": len(docs),
            },
            open(args.json_out, "w"),
            indent=1,
        )
        print(f"\nwrote {args.json_out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
