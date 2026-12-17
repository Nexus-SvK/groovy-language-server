#!/usr/bin/env python3
"""Unified diff of one corpus file's nodes, oracle vs Rust, ignoring parent indexes (which shift
whenever a node is missing). Usage: python3 -I rust/syntax/oracle/diff.py <corpus file stem>"""
import difflib, json, os, subprocess, sys
here = os.path.dirname(os.path.abspath(__file__))
stem = os.path.join(here, "..", "corpus", sys.argv[1])
binary = os.path.join(here, "..", "..", "target", "debug", "syntax-dump")
o = json.load(open(stem + ".oracle.json"))["nodes"]
r = json.loads(subprocess.run([binary, stem + ".groovy"], capture_output=True, text=True, check=True).stdout)["nodes"]
fmt = lambda n: f"{n['kind']} {n['line']}:{n['column']}-{n['lastLine']}:{n['lastColumn']} {n.get('name', '')}"
for line in difflib.unified_diff([fmt(n) for n in o], [fmt(n) for n in r], "groovy", "rust", n=1, lineterm=""):
    print(line)
