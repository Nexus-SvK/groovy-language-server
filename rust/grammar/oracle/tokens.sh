#!/usr/bin/env bash
# Milestone 5c oracle (ADR-018): the token streams Groovy's lexer gives for the syntax corpus,
# the broken files and lexcases/ (TokenDump.java) into oracle/tokens.json.gz, and Java 21's
# character classes (CharTables.java) into data/chars.json.gz. tests/lexer.rs compares the Rust
# lexer with them.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
rust="$(cd "$here/../.." && pwd)"
repo="$(cd "$rust/.." && pwd)"
jdk="${ORACLE_JDK:-/usr/lib/jvm/temurin-21-jdk}"
jar="$repo/build/libs/groovy-language-server-all.jar"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -nowarn -cp "$jar" -d "$out" "$here/TokenDump.java" "$here/CharTables.java" 2>&1 | grep -v '^warning\|^Note' || true
cd "$rust"
files=$(ls syntax/corpus/*.groovy syntax/broken/*.groovy grammar/lexcases/*.groovy)
"$jdk/bin/java" -cp "$jar:$out" TokenDump "$out/tokens.json" "$rust" $files
"$jdk/bin/java" -cp "$jar:$out" CharTables "$out/chars.json"
python3 -I - "$out" "$here/tokens.json.gz" "$here/../data/chars.json.gz" <<'PY'
import gzip, io, json, sys
def write(src, dst):
    data = json.load(open(src, encoding="utf-8"))
    raw = json.dumps(data, separators=(",", ":"), sort_keys=True, ensure_ascii=False).encode()
    buf = io.BytesIO()
    with gzip.GzipFile(fileobj=buf, mode="wb", mtime=0, compresslevel=9) as g:
        g.write(raw)
    open(dst, "wb").write(buf.getvalue())
    print(f"{dst.split('/')[-1]}: {len(raw)} bytes, {len(buf.getvalue())} compressed")
    return data
t = write(sys.argv[1] + "/tokens.json", sys.argv[2])
write(sys.argv[1] + "/chars.json", sys.argv[3])
ex = sum(1 for v in t.values() if "exception" in v)
er = sum(1 for v in t.values() if v["errors"])
print(f"{len(t)} files, {ex} stopped by an exception, {er} with listener errors")
PY
