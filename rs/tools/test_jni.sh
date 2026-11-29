#!/usr/bin/env bash
# Builds libtelluride with the JNI entry points for THIS machine and runs
# tests/jni/JniSmokeTest.java against it in a real JVM (needs javac + java).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --features android
case "$(uname -s)" in Darwin) lib=libtelluride.dylib;; MINGW*|MSYS*|CYGWIN*) lib=telluride.dll;; *) lib=libtelluride.so;; esac
test -f "target/debug/$lib"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
javac -d "$out" tests/jni/com/frostwire/android/core/TellurideNative.java tests/jni/JniSmokeTest.java
java -Djava.library.path="$PWD/target/debug" -cp "$out" JniSmokeTest
