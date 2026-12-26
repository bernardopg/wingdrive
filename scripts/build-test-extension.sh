#!/usr/bin/env bash
# Rebuilds extensions/test-extension/test_extension.wasm, the guest that core/tests/wasm_*_test.rs run.
#
# CI compiles the extension but tests the committed file, because the Rust test job has no
# wasm32 target. Run this after a change to crates/sdk, crates/sdk-macros or the extension,
# and commit the result.
set -euo pipefail
root="$(git rev-parse --show-toplevel)"
extension="$root/extensions/test-extension"

rustup target add wasm32-unknown-unknown
# Panic messages hold source paths. Without the remapping, the home of whoever builds the
# file ends up in it. RUSTFLAGS replaces the flags of the extension's .cargo/config.toml.
RUSTFLAGS="-C link-arg=--export-table --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$root=/wingdrive" \
	cargo build --locked --release --target wasm32-unknown-unknown --manifest-path "$extension/Cargo.toml"
cp "$extension/target/wasm32-unknown-unknown/release/test_extension.wasm" "$extension/test_extension.wasm"
