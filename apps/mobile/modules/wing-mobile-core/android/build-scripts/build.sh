#!/bin/bash
set -e

cd "$(dirname "$0")/../../core"

echo "Building WingDrive Mobile Core for Android..."

OUTPUT_DIR="../android/src/main/jniLibs"
mkdir -p "$OUTPUT_DIR"

# WING_ANDROID_ABIS picks the targets: arm64-v8a for devices, x86_64 for the emulator.
# Example: WING_ANDROID_ABIS="arm64-v8a x86_64" ./build.sh
ABIS="${WING_ANDROID_ABIS:-arm64-v8a}"

TARGET_ARGS=()
for abi in $ABIS; do
	TARGET_ARGS+=(-t "$abi")
done

# sccache makes rebuilds after a clean or a branch switch much faster when it is installed.
if [ -z "$RUSTC_WRAPPER" ] && command -v sccache >/dev/null 2>&1; then
	export RUSTC_WRAPPER=sccache
fi

# Host C flags break the Android build in two ways. The NDK's clang rejects CPU flags such as
# `-march=native` ("unsupported argument 'native' to option '-march='"), and cargo-ndk writes
# its `--target=aarch64-linux-android24` into a generic CFLAGS it finds, so the host compiler
# of build scripts receives it too. Without them, cargo-ndk sets per-target flags only.
unset CFLAGS CXXFLAGS

# CI checks the Gradle side on its own and builds Rust in a separate job.
if [ -n "$WING_SKIP_RUST" ]; then
	echo "WING_SKIP_RUST set, skipping the Rust build"
	exit 0
fi

# release for shipped builds; mobile-dev (no LTO, 16 codegen units) cuts 15-20 min per ABI for local work.
PROFILE="${WING_ANDROID_PROFILE:-release}"

# A missing Rust target fails 500 crates later with "can't find crate for `core`". Name it first.
if command -v rustup >/dev/null 2>&1; then
	installed="$(rustup target list --installed 2>/dev/null || true)"
	for abi in $ABIS; do
		case "$abi" in
			arm64-v8a) triple=aarch64-linux-android ;;
			armeabi-v7a) triple=armv7-linux-androideabi ;;
			x86_64) triple=x86_64-linux-android ;;
			x86) triple=i686-linux-android ;;
			*) continue ;;
		esac
		if ! printf '%s\n' "$installed" | grep -qx "$triple"; then
			echo "error: Rust target $triple ($abi) is not installed. Run: rustup target add $triple" >&2
			exit 1
		fi
	done
fi

echo "Building for: $ABIS ($PROFILE)"
cargo ndk --platform 24 "${TARGET_ARGS[@]}" -o "$OUTPUT_DIR" build --profile "$PROFILE"

# cargo-ndk also copies hashed dependency dylibs (libiroh-<hash>.so, ...); only our library ships.
find "$OUTPUT_DIR" -name 'lib*-*.so' -delete

echo "Android Rust build complete!"
