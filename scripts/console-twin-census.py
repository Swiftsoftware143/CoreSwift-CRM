#!/usr/bin/env python3
"""console-twin-census.py — the gate for the CoreSwift console's minified twins.

Both consoles are CLASSIC scripts: every module shares ONE global scope, so a twin is only
valid if it keeps every top-level name its source declares (a "minified" module that renames
`TAB_RENDERERS` breaks every sibling that calls it), and no two bundles may declare the same
name with const/let/class (that is a page-level SyntaxError: Identifier 'w' has already been
declared).

Measured 2026-12-04: core.min.js had lost 61 top-level names and automation.min.js had lost 15
plus a duplicate `w`; every module threw and the tenant console would not run.

Usage:
  console-twin-census.py [--dir DIR] [--rev REV]
    --dir  modules directory (default: the tenant console in this repo)
    --rev  read the .js/.min.js pair from a git revision instead of the working tree
Exit 0 = every twin preserves its source's top-level names and no cross-bundle collision.
Exit 1 = the twin set is broken (details on stdout).
"""
import argparse, collections, re, subprocess, sys, pathlib

DECL = re.compile(r"^(?:export\s+)?(const|let|class|var|async\s+function|function)\s+([A-Za-z_$][\w$]*)")
LEXICAL = {"const", "let", "class"}


def read_text(path, rev, repo):
    if rev:
        rel = pathlib.Path(path).resolve().relative_to(pathlib.Path(repo).resolve())
        return subprocess.run(["git", "-C", repo, "show", f"{rev}:{rel}"],
                              capture_output=True, text=True).stdout
    return pathlib.Path(path).read_text(encoding="utf-8", errors="replace")


def top_level_names(text):
    out = []
    for line in text.splitlines():
        m = DECL.match(line)
        if m:
            out.append((m.group(1), m.group(2)))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dir", default="/opt/swift/apps/CoreSwift-CRM/www-app/coreswift/modules")
    ap.add_argument("--rev", default=None)
    a = ap.parse_args()
    repo = "/opt/swift/apps/CoreSwift-CRM"
    d = pathlib.Path(a.dir)
    bundles = sorted(p for p in d.glob("*.js") if not p.name.endswith(".min.js"))
    problems, lexical = [], collections.defaultdict(set)

    for src in bundles:
        src_text = read_text(src, a.rev, repo)
        decls = top_level_names(src_text)
        for kind, name in decls:
            if kind in LEXICAL:
                lexical[name].add(src.name)
        twin = src.with_suffix(".min.js")
        if not (twin.exists() or a.rev):
            continue
        if a.rev:
            has = subprocess.run(["git", "-C", repo, "cat-file", "-e", f"{a.rev}:www-app/coreswift/modules/{twin.name}"],
                                 capture_output=True).returncode == 0
            if not has:
                continue
            twin_text = read_text(twin, a.rev, repo)
        else:
            twin_text = twin.read_text(encoding="utf-8", errors="replace")
        gone = sorted({n for _, n in decls if not re.search(r"\b" + re.escape(n) + r"\b", twin_text)})
        if gone:
            problems.append(f"{twin.name}: {len(gone)} top-level name(s) missing from the twin, e.g. {gone[:6]}")
        for kind, name in decls:
            if kind not in LEXICAL and not re.search(r"\b" + re.escape(name) + r"\b", twin_text):
                problems.append(f"{twin.name}: declares {name} but the twin does not carry it")

    for name, files in sorted(lexical.items()):
        if len(files) > 1:
            problems.append(f"cross-bundle collision: {name} declared with const/let/class in {sorted(files)}")

    print(f"twins checked: {sum(1 for p in bundles if (p.with_suffix('.min.js').exists() or a.rev))} / sources: {len(bundles)}")
    if problems:
        print(f"FAIL ({len(problems)}):")
        for p in problems:
            print("  " + p)
        return 1
    print("PASS — every twin preserves its source's top-level names; no cross-bundle collision")
    return 0


if __name__ == "__main__":
    sys.exit(main())
