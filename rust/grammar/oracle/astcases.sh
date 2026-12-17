#!/usr/bin/env bash
# Milestone 5f oracle (ADR-018): the syntax errors Groovy reports for each file of astcases/,
# each compiled alone like the server (rust/resolve/oracle/ResolveDump.java --errors), into
# oracle/astcases.jsonl. tests/ast_checks.rs compares the Rust checks with it.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
rust="$(cd "$here/../.." && pwd)"
repo="$(cd "$rust/.." && pwd)"
jdk="${ORACLE_JDK:-/usr/lib/jvm/temurin-21-jdk}"
jar="$repo/build/libs/groovy-language-server-all.jar"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -nowarn -cp "$jar" -d "$out" "$rust/resolve/oracle/ResolveDump.java" 2>&1 | grep -v '^warning\|^Note' || true
"$jdk/bin/java" -cp "$jar:$out" ResolveDump --errors "$here/../astcases" "$out/ws" > "$out/raw.jsonl"
python3 -I - "$out/raw.jsonl" "$here/astcases.jsonl" <<'PY'
import json, sys
with open(sys.argv[2], "w") as w:
    for line in open(sys.argv[1]):
        d = json.loads(line)
        for e in d["errors"]:
            e.pop("source", None)
        w.write(json.dumps(d, sort_keys=True) + "\n")
PY
wc -l < "$here/astcases.jsonl"
