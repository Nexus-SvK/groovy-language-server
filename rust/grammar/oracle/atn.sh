#!/usr/bin/env bash
# Milestone 5b oracle (ADR-018): dumps the lexer and parser ATNs as Groovy's bundled ANTLR fork
# deserializes them (AtnStructure.java) into oracle/atn.json.gz; tests/atn.rs compares the Rust
# deserializer with it.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
jdk="${ORACLE_JDK:-/usr/lib/jvm/temurin-21-jdk}"
jar="$repo/build/libs/groovy-language-server-all.jar"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -nowarn -cp "$jar" -d "$out" "$here/AtnStructure.java" 2>&1 | grep -v '^warning\|^Note' || true
"$jdk/bin/java" -cp "$jar:$out" AtnStructure "$out/atn.json"
python3 -I - "$out/atn.json" "$here/atn.json.gz" <<'PY'
import gzip, io, json, sys
data = json.load(open(sys.argv[1]))
raw = json.dumps(data, separators=(",", ":"), sort_keys=True).encode()
buf = io.BytesIO()
with gzip.GzipFile(fileobj=buf, mode="wb", mtime=0, compresslevel=9) as g:
    g.write(raw)
open(sys.argv[2], "wb").write(buf.getvalue())
print(f"atn.json.gz: {len(raw)} bytes, {len(buf.getvalue())} compressed")
PY
