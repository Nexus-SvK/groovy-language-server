#!/usr/bin/env python3
"""Writes the tables the class reader embeds (ADR-015, ADR-016) from the oracle's dumps:
- data/groovy-classes.json.gz: facts of every Groovy 4.0.26 class the Java server resolves
  (from oracle/out/groovy-classes.json, made by `ClassOracle classes` over groovy-classes.txt);
- data/core-order.json.gz: for each reflection-backed core JDK type, its methods and
  constructors in the order HotSpot gave them on Temurin 21 (from oracle/out/core-types.json).
Usage: python3 -I rust/classpath/oracle/tables.py"""
import gzip, io, json, os

here = os.path.dirname(os.path.abspath(__file__))
data = os.path.join(here, "..", "data")

def write(name, obj):
    raw = json.dumps(obj, separators=(",", ":"), sort_keys=True).encode()
    buf = io.BytesIO()
    with gzip.GzipFile(fileobj=buf, mode="wb", mtime=0, compresslevel=9) as g:
        g.write(raw)
    with open(os.path.join(data, name), "wb") as f:
        f.write(buf.getvalue())
    print(f"{name}: {len(raw)} bytes, {len(buf.getvalue())} compressed")

def sig(m):
    # The return type is part of the key: bridge methods share name and parameters.
    ret = m.get("returnType", {}).get("name", "")
    return ret + " " + m["name"] + "(" + ",".join(p["type"]["name"] for p in m["parameters"]) + ")"

groovy = json.load(open(os.path.join(here, "out", "groovy-classes.json")))
classes = [c for c in groovy["classes"] if not c.get("unresolved")]
write("groovy-classes.json.gz", {"java.version": groovy["java.version"], "classes": classes})

core = json.load(open(os.path.join(here, "out", "core-types.json")))
order = {c["name"]: {"methods": [sig(m) for m in c["methods"]], "constructors": [sig(m) for m in c["constructors"]]}
         for c in core["classes"] if not c.get("unresolved")}
write("core-order.json.gz", {"java.version": core["java.version"], "order": order})
