#!/usr/bin/env bash
# Turns the JUnit tests into LSP client sessions (ADR-002).
#
# Copies src/test to a temporary folder, swaps `new GroovyServices(` for the recording subclass,
# runs the tests through Gradle against that copy, and writes one
# rust/app-cases/lsp/sessions/<TestClass>.<method>.client.jsonl per test. src/ is not changed.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="$repo/rust/app-cases/lsp/sessions"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cp -r "$repo/src/test/java" "$work/java"
cp -r "$repo/rust/recorder/java/." "$work/java/"
grep -rl 'new GroovyServices(' "$work/java" | xargs sed -i 's/new GroovyServices(/new RecordingServices(/g'

cat > "$work/init.gradle" <<EOF
allprojects {
  afterEvaluate {
    sourceSets.test.java.srcDirs = ["$work/java"]
    test {
      systemProperty "groovyls.recordDir", "$work/out"
      outputs.upToDateWhen { false }
    }
  }
}
EOF

(cd "$repo" && ./gradlew test --no-daemon -q -I "$work/init.gradle")
rm -rf "$out"
mkdir -p "$out"
cp "$work/out/"*.jsonl "$out/"
echo "captured $(ls "$out" | wc -l) sessions into $out"
