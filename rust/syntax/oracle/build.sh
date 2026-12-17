#!/usr/bin/env bash
# Builds the parser oracle and dumps every corpus file with Groovy 4.0.26 on JDK 21 (ADR-014).
# Output: rust/syntax/corpus/<file>.oracle.json next to each <file>.groovy.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
jdk="${ORACLE_JDK:-/usr/lib/jvm/temurin-21-jdk}"
jar="$repo/build/libs/groovy-language-server-all.jar"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -nowarn -cp "$jar" -d "$out" "$here/AstDump.java" 2>&1 | grep -v '^warning' || true
cd "$here/../${1:-corpus}"
for f in *.groovy; do
  "$jdk/bin/java" -cp "$jar:$out" AstDump "$f" > "${f%.groovy}.oracle.json"
done
echo "dumped $(ls *.groovy | wc -l) corpus files"
