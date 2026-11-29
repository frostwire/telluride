#!/usr/bin/env bash
# The gates every commit on telluride-rs must pass. Run from anywhere.
# COVERAGE_FLOOR is a ratchet: raise it when coverage rises, never lower it.
set -euo pipefail
cd "$(dirname "$0")/.."
COVERAGE_FLOOR="${COVERAGE_FLOOR:-90}"

cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --features android -- -D warnings
cargo test
# main.rs is a four-line shell over app::run and cannot be covered in-process.
cargo llvm-cov --ignore-filename-regex 'src/main.rs' --summary-only --fail-under-lines "$COVERAGE_FLOOR"
