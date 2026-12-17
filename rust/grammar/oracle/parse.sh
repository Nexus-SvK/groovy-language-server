#!/usr/bin/env bash
# Milestone 5d oracle (ADR-018): Groovy's parser on the syntax corpus, the broken files and
# lexcases/ (ParseTrace.java) into oracle/parse.json.gz: per file the SLL and LL phases with
# every adaptivePredict call, how each ended, the listener errors and the parse tree. Run with a
# fresh DFA cache per file; a second run with the cache shared across files checks that the
# cache does not change results.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
rust="$(cd "$here/../.." && pwd)"
repo="$(cd "$rust/.." && pwd)"
jdk="${ORACLE_JDK:-/usr/lib/jvm/temurin-21-jdk}"
jar="$repo/build/libs/groovy-language-server-all.jar"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -nowarn -cp "$jar" -d "$out" "$here/ParseTrace.java" 2>&1 | grep -v '^warning\|^Note' || true
cd "$rust"
files=$(ls syntax/corpus/*.groovy syntax/broken/*.groovy grammar/lexcases/*.groovy grammar/parsecases/*.groovy 2>/dev/null)
"$jdk/bin/java" -cp "$jar:$out" ParseTrace "$out/fresh.json" fresh "$rust" $files
"$jdk/bin/java" -cp "$jar:$out" ParseTrace "$out/shared.json" shared "$rust" $files
python3 -I - "$out" "$here/parse.json.gz" <<'PY'
import gzip, io, json, sys
fresh = json.load(open(sys.argv[1] + "/fresh.json", encoding="utf-8"))
shared = json.load(open(sys.argv[1] + "/shared.json", encoding="utf-8"))
differ = [f for f in fresh if fresh[f] != shared[f]]
print(f"{len(differ)} files differ between a fresh and a shared DFA cache: {differ[:5]}")
raw = json.dumps(fresh, separators=(",", ":"), sort_keys=True, ensure_ascii=False).encode()
buf = io.BytesIO()
with gzip.GzipFile(fileobj=buf, mode="wb", mtime=0, compresslevel=9) as g:
    g.write(raw)
open(sys.argv[2], "wb").write(buf.getvalue())
ok = sum(1 for v in fresh.values() if v["phases"][-1]["outcome"] == "ok")
ll = sum(1 for v in fresh.values() if len(v["phases"]) == 2)
calls = sum(len(p["trace"]) for v in fresh.values() for p in v["phases"])
print(f"parse.json.gz: {len(raw)} bytes, {len(buf.getvalue())} compressed; {len(fresh)} files, {ok} parse, {ll} needed LL, {calls} predictions")
PY
