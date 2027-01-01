# Makefile for telluride-rs. `make` lists the commands.
#
# Every build, test, release and CI job goes through these targets, so nobody (people, agents,
# GitHub Actions) has to remember the long cargo lines. Nothing is committed unless `make clippy`
# is clean, and `make gates` is what CI runs.
.PHONY: deny msrv help tasks build build-nojs check fmt fmt-check clippy lint test test-nojs tools-test coverage lcov \
	gates live doc install clean update outdated jni jni-test jni-android fuzz-build fuzz-list fuzz health \
	drift release release-status release-preflight release-bump release-crates bench

default: help

CARGO ?= /usr/bin/env cargo
# CI passes CARGO_FLAGS=--locked so a stale Cargo.lock fails instead of being rewritten.
CARGO_FLAGS ?=
# A ratchet: raise it when coverage rises, never lower it.
COVERAGE_FLOOR ?= 94
COVERAGE_IGNORE := src/main.rs
# The build number is the crate's major version (55.0.0 is build 55).
BUILD ?= $(shell sed -n 's/^version = "\([0-9]*\)\..*/\1/p' Cargo.toml | head -1)
FUZZ_SECONDS ?= 60
# The oldest Rust that Cargo.toml promises to build with.
MSRV = $(shell sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)
# cargo-fuzz builds for the host explicitly (build scripts must not get the sanitizer flags).
FUZZ_HOST = $(shell rustc +nightly -vV | sed -n 's/host: //p')

# ----------------------------------------------------------------------------------------------------------------------
# Build
# ----------------------------------------------------------------------------------------------------------------------

build: ## Release binary: target/release/telluride (TARGET=<rust target> to cross-build)
	$(CARGO) build --release $(if $(TARGET),--target $(TARGET)) $(CARGO_FLAGS)

build-nojs: ## Release binary without the JavaScript engine (smaller, no challenge solver)
	$(CARGO) build --release --no-default-features $(CARGO_FLAGS)

check: ## Type-check without building
	$(CARGO) check --all-targets $(CARGO_FLAGS)

doc: ## Build the API documentation (docs.rs warnings are errors)
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc --no-deps $(CARGO_FLAGS)

install: ## Install the telluride binary into ~/.cargo/bin (from this checkout, with the committed Cargo.lock)
	$(CARGO) install --path . --locked --force

clean: ## Remove build artifacts of this crate
	$(CARGO) clean

# ----------------------------------------------------------------------------------------------------------------------
# Quality gates
# ----------------------------------------------------------------------------------------------------------------------

fmt: ## Format the code
	$(CARGO) fmt

fmt-check:
	$(CARGO) fmt --check

lint:
	$(CARGO) clippy --all-targets $(CARGO_FLAGS) -- -D warnings
	$(CARGO) clippy --manifest-path jni/Cargo.toml $(CARGO_FLAGS) -- -D warnings

clippy: fmt lint ## Strict lint (fails on any warning), library, binary, tests, benches and the JNI crate. Must be clean before every commit

test: ## Run all tests
	$(CARGO) test $(CARGO_FLAGS)

test-nojs: ## Run all tests without the JavaScript engine
	$(CARGO) test --no-default-features $(CARGO_FLAGS)

tools-test: ## Run the tests of the Python tooling (tools/*.py)
	python3 -m unittest discover -s tests/tools -v

coverage: ## Test coverage; fails under COVERAGE_FLOOR percent of lines (needs cargo-llvm-cov)
	$(CARGO) llvm-cov --ignore-filename-regex '$(COVERAGE_IGNORE)' --summary-only --fail-under-lines $(COVERAGE_FLOOR)

lcov: ## Coverage as lcov.info
	$(CARGO) llvm-cov --ignore-filename-regex '$(COVERAGE_IGNORE)' --lcov --output-path lcov.info

deny: ## Check dependencies against deny.toml (advisories, licenses, bans, sources), the Android library's too
	$(CARGO) deny --locked check
	$(CARGO) deny --manifest-path jni/Cargo.toml --config $(CURDIR)/deny.toml --locked check

msrv: ## Type-check the crate and the Android library with the oldest Rust that Cargo.toml promises (needs that toolchain)
	$(CARGO) +$(MSRV) check --all-targets --locked
	$(CARGO) +$(MSRV) check --manifest-path jni/Cargo.toml --all-targets --locked

gates: fmt-check lint doc test coverage ## Everything a commit must pass (what CI runs): fmt, clippy, docs, tests, coverage floor

live: ## Live-network smoke tests (they hit real sites; never part of CI)
	$(CARGO) test $(CARGO_FLAGS) -- --ignored

bench: ## Micro-benchmarks
	$(CARGO) bench $(CARGO_FLAGS)

update: ## Update Cargo.lock to the newest compatible versions, then show what is still behind
	$(CARGO) update
	@$(CARGO) update --dry-run --verbose 2>&1 | grep -i "available" || echo "Nothing newer is available."

outdated: ## Dependencies with a newer (possibly incompatible) version
	@$(CARGO) update --dry-run --verbose 2>&1 | grep -i "available" || echo "Nothing newer is available."

# ----------------------------------------------------------------------------------------------------------------------
# JNI library (Android ships it; desktop JVMs are better served by the command-line program)
# ----------------------------------------------------------------------------------------------------------------------

jni: ## JNI library for this machine (libtelluride_jni.dylib/.so/.dll in jni/target/release); TARGET=<rust target> for another
	tools/build_jni.sh $(TARGET)

jni-android: ## libtelluride_jni.so for arm64-v8a and x86_64 (needs cargo-ndk and the NDK)
	tools/build_jni.sh android

jni-test: ## Load the JNI library in a real JVM and run the smoke test
	tools/test_jni.sh

# ----------------------------------------------------------------------------------------------------------------------
# Fuzzing (nightly + cargo-fuzz)
# ----------------------------------------------------------------------------------------------------------------------

fuzz-build: ## Build every fuzz target
	$(CARGO) +nightly fuzz build --target $(FUZZ_HOST)

fuzz-list: ## List the fuzz targets
	@$(CARGO) +nightly fuzz list

fuzz: ## Fuzz one target for FUZZ_SECONDS: make fuzz TARGET=<name> [FUZZ_SECONDS=60]
	@test -n "$(TARGET)" || { echo "usage: make fuzz TARGET=<name> [FUZZ_SECONDS=60]; targets: make fuzz-list"; exit 1; }
	$(CARGO) +nightly fuzz run --target $(FUZZ_HOST) $(TARGET) -- -max_total_time=$(FUZZ_SECONDS) -rss_limit_mb=2048

# ----------------------------------------------------------------------------------------------------------------------
# Extractors
# ----------------------------------------------------------------------------------------------------------------------

health: build ## Build, then run the extractor health check on this machine; ONLY=Key,Key for some (see docs/HEALTH.md)
	python3 tools/health_check.py $(if $(ONLY),--only $(ONLY))

drift: ## What yt-dlp changed since we last synced (needs YTDLP_DIR=<yt-dlp clone>, see skills/telluride-extractor-sync)
	@test -n "$(YTDLP_DIR)" || { echo "set YTDLP_DIR to a yt-dlp clone: git clone --filter=blob:none https://github.com/yt-dlp/yt-dlp"; exit 1; }
	python3 tools/extractor_sync.py --ytdlp $(YTDLP_DIR)

# ----------------------------------------------------------------------------------------------------------------------
# Release (maintainer's Mac: signing needs the Developer ID and the DigiCert token). BUILD defaults to this crate's
# major version. A dry run by default; GO=1 does it. FROM=<phase> or ONLY=<phase> to restart or run one phase.
# ----------------------------------------------------------------------------------------------------------------------

release: ## Release build BUILD: dry run, or `make release GO=1` (tag, CI build, sign, notarize, publish, update frostwire.com)
	tools/release.sh $(BUILD) $(if $(GO),--go) $(if $(FROM),--from $(FROM)) $(if $(RELEASE_ONLY),--only $(RELEASE_ONLY))

release-status: ## Which release phases are done for BUILD
	tools/release.sh status $(BUILD)

release-preflight: ## Check that this machine can release (tools, token, signing identity)
	tools/release.sh preflight

release-bump: ## Point FrostWire's telluride submodule at a commit by hand (the frostwire phase of `make release GO=1` does it for the tag)
	tools/release.sh bump

release-crates: ## Publish the crate to crates.io for BUILD by hand (dry run; GO=1 publishes; the crates phase of `make release GO=1` does it)
	tools/release.sh crates $(BUILD) $(if $(GO),--go)

# ----------------------------------------------------------------------------------------------------------------------

help tasks: ## Show this help
	@echo "telluride-rs make targets:"
	@grep -E '^[a-zA-Z_-]+:.*##' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*## "}; {printf "\033[36m%-18s\033[0m %s\n", $$1, $$2}'
