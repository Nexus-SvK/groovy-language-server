#!/usr/bin/env bash
# Dumps every unit 4 case with the resolution oracle on Temurin 21 (ADR-014): corpus/<case>/oracle.json.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
jdk="${ORACLE_JDK:-/usr/lib/jvm/temurin-21-jdk}"
jar="$repo/build/libs/groovy-language-server-all.jar"
# On the corpus's file system: Files.walk lists a folder in its order, and tmpfs lists newest first.
mkdir -p "$here/../../target"
out="$(mktemp -d "$here/../../target/oracle.XXXXXX")"
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -nowarn -cp "$jar" -d "$out/classes" "$here/ResolveDump.java" 2>&1 | grep -v '^warning\|^Note' || true
n=0
for case in "$here"/../corpus/*/; do
  name="$(basename "$case")"
  "$jdk/bin/java" -cp "$jar:$out/classes" ResolveDump "$case" "$out/ws/$name" > "$case/oracle.json" 2> "$case/oracle.stderr" || echo "failed: $name"
  [ -s "$case/oracle.stderr" ] || rm -f "$case/oracle.stderr"
  n=$((n + 1))
done
echo "dumped $n cases"
