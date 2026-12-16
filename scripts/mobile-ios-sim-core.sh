#!/usr/bin/env bash
# Build the embedded core for the arm64 iOS Simulator on Linux, with x86Sim's iOS SDK and clang
# wrapper (docs/core/mobile-development.mdx, "iOS Simulator on Linux"). On macOS use
# `cargo xtask build-mobile`.
#
# Needs x86sim on PATH with its SDK set up (`x86sim dev setup sdk --xip Xcode.xip`), clang,
# llvm-ar and llvm-ranlib.
set -euo pipefail

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
cd "$root"
command -v x86sim >/dev/null || { echo "x86sim is not on PATH" >&2; exit 1; }

target=aarch64-apple-ios-sim
t=${target//-/_}
min=${IPHONEOS_DEPLOYMENT_TARGET:-18.0}
sdk=${IOS_SIM_SDK:-$HOME/.config/swiftpm/swift-sdks/darwin.artifactbundle/Developer/Platforms/iPhoneSimulator.platform/Developer/SDKs/iPhoneSimulator.sdk}
[ -d "$sdk" ] || { echo "no iOS Simulator SDK at $sdk: x86sim dev setup sdk --xip Xcode.xip" >&2; exit 1; }

# cc-rs and cargo call one program as compiler and linker: clang with the SDK and ld64.lld.
tools=$root/target/ios-sim-tools
mkdir -p "$tools"
printf '#!/bin/sh\nexec x86sim tool %s-cc "$@"\n' "$target" > "$tools/$target-cc"
chmod +x "$tools/$target-cc"
# Vendored OpenSSL asks xcrun for the SDK; x86Sim has a stand-in.
x86sim tool --wrappers "$tools/xcode" >/dev/null
export PATH="$tools/xcode:$PATH"

rustup target add "$target" >/dev/null
# A host that exports CFLAGS with -march=native breaks every C dependency: clang rejects an x86
# CPU name for arm64.
unset CFLAGS CXXFLAGS CPPFLAGS LDFLAGS
export IPHONEOS_DEPLOYMENT_TARGET=$min SDKROOT=$sdk
export CARGO_TARGET_AARCH64_APPLE_IOS_SIM_LINKER="$tools/$target-cc"
export "CC_$t=$tools/$target-cc" "CXX_$t=$tools/$target-cc"
# GNU ar and ranlib do not write Mach-O archives.
export "AR_$t=llvm-ar" "RANLIB_$t=llvm-ranlib"
export "CFLAGS_$t=-isysroot $sdk" "CXXFLAGS_$t=-isysroot $sdk"
export "BINDGEN_EXTRA_CLANG_ARGS_$t=--target=arm64-apple-ios$min-simulator -isysroot $sdk"

cargo build --release -p wing-mobile-core --target "$target" "$@"

out=apps/mobile/modules/wing-mobile-core/ios/libs/simulator
mkdir -p "$out"
cp "target/$target/release/libwing_mobile_core.a" "$out/"
echo "$root/$out/libwing_mobile_core.a"
