#!/usr/bin/env bash
# Milestone 5a (ADR-018): extracts Groovy 4.0.26's serialized lexer and parser ATNs, rule, mode
# and channel names and the token vocabulary from the server jar into data/grammar.json.gz.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
jdk="${ORACLE_JDK:-/usr/lib/jvm/temurin-21-jdk}"
jar="$repo/build/libs/groovy-language-server-all.jar"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -nowarn -cp "$jar" -d "$out" "$here/AtnDump.java" 2>&1 | grep -v '^warning' || true
"$jdk/bin/java" -cp "$jar:$out" AtnDump "$out/grammar.json"
python3 -I - "$out/grammar.json" "$here/../data/grammar.json.gz" <<'PY'
import gzip, io, json, sys
data = json.load(open(sys.argv[1]))
raw = json.dumps(data, separators=(",", ":"), sort_keys=True).encode()
buf = io.BytesIO()
with gzip.GzipFile(fileobj=buf, mode="wb", mtime=0, compresslevel=9) as g:
    g.write(raw)
open(sys.argv[2], "wb").write(buf.getvalue())
print(f"grammar.json.gz: {len(raw)} bytes, {len(buf.getvalue())} compressed")
PY
