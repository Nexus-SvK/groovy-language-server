#!/usr/bin/env bash
# Milestone 5d oracle (ADR-018): the decisions the generated GroovyParser passes to
# adaptivePredict (read from its bytecode with javap) into oracle/adaptive-decisions.json. Every
# other decision is LL(1) code; tests/ll1.rs checks the Rust analysis gives the same split.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
jdk="${ORACLE_JDK:-/usr/lib/jvm/temurin-21-jdk}"
jar="$repo/build/libs/groovy-language-server-all.jar"
"$jdk/bin/javap" -c -p -cp "$jar" org.apache.groovy.parser.antlr4.GroovyParser | python3 -I -c '
import json, re, sys
lines = sys.stdin.read().split("\n")
found = set()
for i, l in enumerate(lines):
    if "ParserATNSimulator.adaptivePredict" not in l:
        continue
    for j in range(i - 1, i - 6, -1):
        m = re.search(r"\b(iconst_(\d)|bipush\s+(\d+)|sipush\s+(\d+))", lines[j])
        if m:
            found.add(int(m.group(2) or m.group(3) or m.group(4)))
            break
    else:
        sys.exit(f"no decision constant before line {i}")
json.dump(sorted(found), open(sys.argv[1], "w"))
print(len(found), "decisions call adaptivePredict")
' "$here/adaptive-decisions.json"
