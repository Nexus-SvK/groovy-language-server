#!/bin/sh
# Runs the Java oracle on Temurin 21 (ADR-014) and writes oracle/out/*.json.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
J=${JDK21:-/usr/lib/jvm/temurin-21-jdk}/bin
server="$repo/build/libs/groovy-language-server-all.jar"
widget="$repo/rust/app-cases/lsp/sessions/Manual.config.classpath_jar.files/lib/widget.jar"
fixture="$here/fixture/fixture.jar"
[ -f "$fixture" ] || "$here/fixture/build.sh"
bin=$(mktemp -d)
trap 'rm -rf "$bin"' EXIT
"$J/javac" -nowarn -cp "$server" -d "$bin" "$here/ClassOracle.java"
mkdir -p "$here/out"
run() { "$J/java" -cp "$server:$bin" ClassOracle "$@"; }
run classes "$here/out/classes.json" "$widget" "$fixture" -- $(grep -v '^#' "$here/classes.txt")
run classes "$here/out/classes-wide.json" -- $(cat "$here/classes-wide.txt")
run index "$here/out/index-none.json"
run index "$here/out/index-widget.json" "$widget"
run index "$here/out/index-widget-fixture.json" "$widget" "$fixture"
