#!/usr/bin/env python3
"""Compares the Rust parser's dump with the Groovy oracle for every corpus file (ADR-009).

Usage: python3 -I rust/syntax/oracle/compare.py [--show N] [file-prefix]
Runs rust/syntax/target/debug/syntax-dump on the corpus and prints, per file, whether the error
verdict and every indexed node (kind, position, parent, name) match, with the first difference.
"""
import glob, json, os, subprocess, sys

here = os.path.dirname(os.path.abspath(__file__))
corpus = os.path.normpath(os.path.join(here, "..", "corpus"))
binary = os.path.normpath(os.path.join(here, "..", "target", "debug", "syntax-dump"))
args = sys.argv[1:]
show = 0
if args and args[0] == "--show":
    show = int(args[1]); args = args[2:]
prefix = args[0] if args else ""

files = sorted(f for f in glob.glob(os.path.join(corpus, prefix + "*.groovy")))
out = subprocess.run([binary] + files, capture_output=True, text=True, check=True).stdout.splitlines()
rust = {json.loads(l)["file"]: json.loads(l) for l in out}

exact = nodes_total = nodes_ok = 0
verdict_ok = 0
for f in files:
    name = os.path.basename(f)
    oracle = json.load(open(f[: -len(".groovy")] + ".oracle.json"))
    mine = rust[name]
    ov, mv = oracle["error"] is not None, mine["error"] is not None
    if ov == mv:
        verdict_ok += 1
    a, b = oracle["nodes"], mine["nodes"]
    nodes_total += len(a)
    first = None
    for i, n in enumerate(a):
        m = b[i] if i < len(b) else None
        if m is not None and all(n.get(k) == m.get(k) for k in ("kind", "line", "column", "lastLine", "lastColumn", "parent", "name")):
            nodes_ok += 1
        elif first is None:
            first = i
    if first is None and len(a) != len(b):
        first = len(a)
    if first is None and ov == mv:
        exact += 1
        continue
    msg = f"{name}: verdict groovy={'err' if ov else 'ok'} rust={'err' if mv else 'ok'}"
    if first is not None:
        msg += f"; nodes {len(a)} vs {len(b)}, first difference at {first}"
        if show:
            for i in range(first, min(first + show, max(len(a), len(b)))):
                g = a[i] if i < len(a) else None
                r = b[i] if i < len(b) else None
                fmt = lambda n: "-" if n is None else f"{n['kind']} {n['line']}:{n['column']}-{n['lastLine']}:{n['lastColumn']} p={n['parent']} {n.get('name','')}"
                msg += f"\n    [{i}] groovy {fmt(g)}\n         rust   {fmt(r)}"
    print(msg)
print(f"\n{exact}/{len(files)} files match exactly; error verdict {verdict_ok}/{len(files)}; "
      f"nodes in place {nodes_ok}/{nodes_total}")
