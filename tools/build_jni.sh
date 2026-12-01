#!/usr/bin/env bash
# Builds the JNI library (jni/, libtelluride_jni) in release mode.
#
#   tools/build_jni.sh                 this machine's OS and CPU (a desktop JVM: macOS .dylib, Linux .so, Windows .dll)
#   tools/build_jni.sh <rust-target>   another target, e.g. aarch64-apple-darwin (the target must be installed:
#                                      rustup target add <rust-target>, and the linker for it available)
#   tools/build_jni.sh android         arm64-v8a and x86_64 jniLibs for an Android app (needs cargo-ndk and NDK 27.2)
#
# The result path is printed on the last line. Releases do NOT ship the desktop libraries: on a desktop JVM
# we recommend running the `telluride` command-line program instead (see README.md, "Use from Java").
set -euo pipefail
cd "$(dirname "$0")/../jni"

if [ "${1:-}" = "android" ]; then
  command -v cargo-ndk >/dev/null || { echo "cargo-ndk is missing: cargo install cargo-ndk" >&2; exit 1; }
  rustup target add aarch64-linux-android x86_64-linux-android >/dev/null
  cargo ndk -t arm64-v8a -t x86_64 -P 24 -o jniLibs build --release --locked
  echo "$PWD/jniLibs"
  exit 0
fi

target_args=()
dir=target/release
if [ -n "${1:-}" ]; then
  target_args=(--target "$1")
  dir="target/$1/release"
fi
cargo build --release --locked ${target_args[@]+"${target_args[@]}"}

case "${1:-$(uname -s)}" in
  *apple-darwin|Darwin) lib=libtelluride_jni.dylib ;;
  *windows*|MINGW*|MSYS*|CYGWIN*) lib=telluride_jni.dll ;;
  *) lib=libtelluride_jni.so ;;
esac
test -f "$dir/$lib"
echo "$PWD/$dir/$lib"
