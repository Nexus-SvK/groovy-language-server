#!/bin/sh
# Dumps the same facts from the Rust reader (pointed at the JDK the oracle ran on) and compares
# them with oracle/out/*.json. Run ./run.sh first.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
jdk=${JDK21:-/usr/lib/jvm/temurin-21-jdk}
widget="$repo/rust/app-cases/lsp/sessions/Manual.config.classpath_jar.files/lib/widget.jar"
fixture="$here/fixture/fixture.jar"
cargo build -q --release --example dump --manifest-path "$here/../Cargo.toml"
dump="$here/../../target/release/examples/dump"
mkdir -p "$here/rust-out"
"$dump" classes "$here/rust-out/classes.json" --jdk "$jdk" "$widget" "$fixture" -- $(grep -v '^#' "$here/classes.txt")
"$dump" classes "$here/rust-out/classes-wide.json" --jdk "$jdk" -- $(cat "$here/classes-wide.txt")
"$dump" index "$here/rust-out/index-none.json" --jdk "$jdk"
"$dump" index "$here/rust-out/index-widget.json" --jdk "$jdk" "$widget"
"$dump" index "$here/rust-out/index-widget-fixture.json" --jdk "$jdk" "$widget" "$fixture"
python3 -I "$here/compare.py" "$here/out" "$here/rust-out" "$@"
