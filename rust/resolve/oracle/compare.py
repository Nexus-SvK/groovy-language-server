#!/usr/bin/env python3
"""Compares the Rust resolver (rust/target/debug/resolve-dump) with the resolution oracle on every
unit 4 case, and summarizes: compile order of files, node structure (kind, position, parent,
name), each fact key, and the "unable to resolve" errors.

Usage: python3 -I rust/resolve/oracle/compare.py [--show KEY [N]] [--case PREFIX]
  --show KEY  lists up to N (default 15) mismatches of that fact key ("structure", "order",
              "errors" also work)."""
import collections, glob, json, os, subprocess, sys

here = os.path.dirname(os.path.abspath(__file__))
corpus = os.path.normpath(os.path.join(here, "..", "corpus"))
binary = os.path.normpath(os.path.join(here, "..", "..", "target", "debug", "resolve-dump"))
jdk = os.environ.get("ORACLE_JDK", "/usr/lib/jvm/temurin-21-jdk")
args = sys.argv[1:]
show, limit, prefix = None, 15, ""
while args:
    a = args.pop(0)
    if a == "--show":
        show = args.pop(0)
        if args and args[0].isdigit():
            limit = int(args.pop(0))
    elif a == "--case":
        prefix = args.pop(0)

STRUCT = ("kind", "line", "column", "lastLine", "lastColumn", "parent", "name")
stats = collections.defaultdict(lambda: [0, 0])
shown = []

def note(key, ok, detail):
    stats[key][0] += ok
    stats[key][1] += 1
    if not ok and show == key and len(shown) < limit:
        shown.append(detail)

for case in sorted(glob.glob(os.path.join(corpus, prefix + "*"))):
    name = os.path.basename(case)
    oracle = json.load(open(os.path.join(case, "oracle.json")))
    if oracle.get("crash"):
        # Groovy crashed in the Java run: not compared (ADR-017).
        note("crashed (ADR-017)", True, "")
        continue
    r = subprocess.run([binary, case, os.path.join(case, "oracle.json"), "--jdk", jdk], capture_output=True, text=True)
    if r.returncode != 0:
        note("run", False, f"{name}: {r.stderr.strip()}")
        continue
    mine = json.loads(r.stdout)
    of = [f["file"] for f in oracle["files"]]
    mf = [f["file"] for f in mine["files"]]
    note("order", of == mf, f"{name}: {of} vs {mf}")
    by_file = {f["file"]: f for f in mine["files"]}
    for f in oracle["files"]:
        m = by_file.get(f["file"], {"nodes": []})["nodes"]
        o = f["nodes"]
        same_shape = [n for n in zip(o, m) if all(n[0].get(k) == n[1].get(k) for k in STRUCT)]
        for i, n in enumerate(o):
            mn = m[i] if i < len(m) else None
            ok = mn is not None and all(n.get(k) == mn.get(k) for k in STRUCT)
            note("structure", ok, f"{name} {f['file']} [{i}] {[n.get(k) for k in STRUCT]} vs {mn and [mn.get(k) for k in STRUCT]}")
            if not ok:
                continue
            for k, v in n.items():
                if k in STRUCT:
                    continue
                note(k, mn.get(k, "<missing>") == v, f"{name} [{i}] {n['kind']} {n.get('name','')} {k}: {v!r} vs {mn.get(k, '<missing>')!r}")
    # Diagnostics as the Java server publishes them (handleErrorCollector): per syntax error,
    # its file, 0-based range, severity and message. Resolution errors must match exactly; parse
    # errors are counted apart (tree-sitter's positions, unit 5).
    root = oracle["root"][len("file://"):]
    def lsp(l, c):
        if l == -1: return None
        c = 0 if c == -1 else c
        return [l - 1 if l > 0 else l, c - 1 if c > 0 else c]
    def odiag(e):
        s, t = lsp(e["line"], e["column"]), lsp(e["lastLine"], e["lastColumn"])
        rng = s + t if s and t else [0, 0, 0, 0]
        src = e["source"][len(root):] if e["source"].startswith(root) else e["source"]
        return (src, rng, 1 if e["fatal"] else 2, e["message"])
    od = sorted(odiag(e) for e in oracle["errors"] if e["kind"] == "syntax")
    md = sorted((d["file"], d["range"], d["severity"], d["message"]) for d in mine.get("diagnostics", []))
    resolution = lambda ds: [d for d in ds if d[3].startswith("unable to resolve")]
    parse = lambda ds: [d for d in ds if not d[3].startswith("unable to resolve")]
    note("diag-resolution", resolution(od) == resolution(md), f"{name}: {resolution(od)} vs {resolution(md)}")
    if parse(od) or parse(md):
        note("diag-parse", [d[:3] for d in parse(od)] == [d[:3] for d in parse(md)], f"{name}: {parse(od)} vs {parse(md)}")
    unresolved = lambda errs: sorted((e.get("message", "").split("\n")[0], e.get("line"), e.get("column")) for e in errs if e.get("message", "").startswith("unable to resolve"))
    ou, mu = unresolved(oracle["errors"]), unresolved(mine["errors"])
    note("errors", ou == mu, f"{name}: {ou} vs {mu}")

print(f"{'key':<16}{'match':>10}{'total':>8}")
for k in sorted(stats, key=lambda k: (k not in ("run", "order", "structure", "errors"), k)):
    ok, total = stats[k]
    print(f"{k:<16}{ok:>10}{total:>8}{'' if ok == total else '   <-'}")
for s in shown:
    print(s)
