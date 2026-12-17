#!/bin/sh
# Builds fixture.jar (multi-release) with Temurin 21. Named is compiled with -parameters so it
# carries MethodParameters; the rest are compiled without, as most jars are.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
J=${JDK21:-/usr/lib/jvm/temurin-21-jdk}/bin
out=$(mktemp -d)
mkdir -p "$out/root" "$out/v11" "$out/v22src" "$out/root/META-INF/versions/11" "$out/root/META-INF/versions/22"
"$J/javac" -g --release 17 -parameters -d "$out/root" "$here/src/fixture/Named.java"
"$J/javac" -g --release 17 -d "$out/root" -cp "$out/root" $(find "$here/src" -name '*.java' ! -name Named.java)
"$J/javac" --release 11 -d "$out/root/META-INF/versions/11" "$here/src11/fixture/Versioned.java"
# JDK 21 cannot target 22: a class file is still a class file, write version 66 by hand.
"$J/javac" --release 17 -d "$out/v22src" "$here/src22/fixture/Versioned.java"
mkdir -p "$out/root/META-INF/versions/22/fixture"
python3 - "$out/v22src/fixture/Versioned.class" "$out/root/META-INF/versions/22/fixture/Versioned.class" <<'PY'
import sys
b = bytearray(open(sys.argv[1], 'rb').read())
b[6:8] = (66).to_bytes(2, 'big')
open(sys.argv[2], 'wb').write(b)
PY
printf 'Manifest-Version: 1.0\nMulti-Release: true\n' > "$out/manifest"
rm -f "$here/fixture.jar"
"$J/jar" --create --file "$here/fixture.jar" --manifest "$out/manifest" -C "$out/root" .
rm -rf "$out"
