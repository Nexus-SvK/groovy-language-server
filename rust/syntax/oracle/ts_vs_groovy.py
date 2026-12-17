#!/usr/bin/env python3
"""Reads ts-check output on stdin and compares tree-sitter's error/no-error verdict per corpus file
with the Groovy oracle's."""
import json, sys
ok = 0
for line in sys.stdin:
    f, r = line.rstrip("\n").split("\t")
    o = json.load(open(f[:-len(".groovy")] + ".oracle.json"))
    e = o["error"]
    g = f"err {e['line']}:{e['column']}" if e else "ok"
    t = "ok" if r == "ok" else "err " + r
    if (g == "ok") != (t == "ok"):
        print(f"MISMATCH {f}: groovy={g} tree-sitter={t}")
    elif g != "ok":
        print(f"both err {f}: groovy={g} tree-sitter={t}")
    else:
        ok += 1
print(f"{ok} files clean in both")
