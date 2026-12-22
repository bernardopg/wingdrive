#!/usr/bin/env bash
# Build the embedded core for the arm64 iOS Simulator on Linux, with x86Sim's iOS SDK and clang
# wrapper (docs/core/mobile-development.mdx, "iOS Simulator on Linux"). On macOS use
# `cargo xtask build-mobile`. With --device as the first argument it builds for a physical iPhone
# instead, for scripts/mobile-ios-ipa.sh.
#
# Needs x86sim on PATH with its SDK set up (`x86sim dev setup sdk --xip Xcode.xip`), clang,
# llvm-ar and llvm-ranlib.
set -euo pipefail

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
cd "$root"
command -v x86sim >/dev/null || { echo "x86sim is not on PATH" >&2; exit 1; }

platforms=$HOME/.config/swiftpm/swift-sdks/darwin.artifactbundle/Developer/Platforms
if [ "${1:-}" = --device ]; then
	shift
	target=aarch64-apple-ios kind=device tools=$root/target/ios-device-tools triple_suffix=
	sdk=${IOS_DEVICE_SDK:-$platforms/iPhoneOS.platform/Developer/SDKs/iPhoneOS.sdk}
	# As in .github/workflows/ios.yml.
	c_flags="-fno-stack-check -fno-stack-protector"
else
	target=aarch64-apple-ios-sim kind=simulator tools=$root/target/ios-sim-tools triple_suffix=-simulator
	sdk=${IOS_SIM_SDK:-$platforms/iPhoneSimulator.platform/Developer/SDKs/iPhoneSimulator.sdk}
	c_flags=
fi
t=${target//-/_}
min=${IPHONEOS_DEPLOYMENT_TARGET:-18.0}
[ -d "$sdk" ] || { echo "no iOS SDK at $sdk: x86sim dev setup sdk --xip Xcode.xip" >&2; exit 1; }

# cc-rs and cargo call one program as compiler and linker: clang with the SDK and ld64.lld.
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
linker_var=CARGO_TARGET_${t^^}_LINKER
export "$linker_var=$tools/$target-cc"
export "CC_$t=$tools/$target-cc" "CXX_$t=$tools/$target-cc"
# GNU ar and ranlib do not write Mach-O archives.
export "AR_$t=llvm-ar" "RANLIB_$t=llvm-ranlib"
export "CFLAGS_$t=-isysroot $sdk${c_flags:+ $c_flags}" "CXXFLAGS_$t=-isysroot $sdk"
export "BINDGEN_EXTRA_CLANG_ARGS_$t=--target=arm64-apple-ios$min$triple_suffix -isysroot $sdk"

out=apps/mobile/modules/wing-mobile-core/ios/libs/$kind
mkdir -p "$out"
if [ "$kind" = device ]; then
	# A static library does not carry its native dependencies. rustc prints them, and the podspec
	# links what this file lists.
	log=$tools/rustc.log
	cargo rustc --locked --release -p wing-mobile-core --target "$target" --crate-type staticlib "$@" \
		-- --print native-static-libs 2>&1 | tee "$log"
	sed -n 's/.*native-static-libs: //p' "$log" | tail -1 > "$out/native-static-libs.txt"
	test -s "$out/native-static-libs.txt"
else
	cargo build --release -p wing-mobile-core --target "$target" "$@"
fi

cp "target/$target/release/libwing_mobile_core.a" "$out/"
echo "$root/$out/libwing_mobile_core.a"
