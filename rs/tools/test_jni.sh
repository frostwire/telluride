#!/usr/bin/env bash
# Builds the JNI library (rs/jni) for THIS machine and runs tests/jni/JniSmokeTest.java
# against it in a real JVM (needs javac + java).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --manifest-path jni/Cargo.toml
case "$(uname -s)" in Darwin) lib=libtelluride_jni.dylib;; MINGW*|MSYS*|CYGWIN*) lib=telluride_jni.dll;; *) lib=libtelluride_jni.so;; esac
test -f "jni/target/debug/$lib"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
javac -d "$out" tests/jni/com/frostwire/android/core/TellurideNative.java tests/jni/JniSmokeTest.java
java -Djava.library.path="$PWD/jni/target/debug" -cp "$out" JniSmokeTest
