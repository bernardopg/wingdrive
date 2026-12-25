#!/usr/bin/env bash
# Build an unsigned Release .ipa for physical iPhones on Linux, with x86Sim's Apple SDK and
# toolchain (docs/core/mobile-development.mdx, "Unsigned build for a device on Linux"). It follows
# .github/workflows/ios.yml, which stays the source of every published .ipa.
#
#   scripts/mobile-ios-ipa.sh [--no-core]     --no-core: keep the embedded core already built
#
# Needs x86sim with its SDK, `swift-frontend`, `cocoapods` and `metal` set up, bun, and the Node
# version of .nvmrc (mise is used when it has it). JOBS limits parallel compiles (default 6).
set -euo pipefail

root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
cd "$root"
core=1
case "${1:-}" in
	"") ;;
	--no-core) core=0 ;;
	*) echo "usage: $0 [--no-core]" >&2; exit 2 ;;
esac

[ "$(uname)" = Linux ] || { echo "on macOS use Xcode, as .github/workflows/ios.yml does" >&2; exit 1; }
for tool in x86sim bun pod python3 zip; do
	command -v "$tool" >/dev/null || { echo "$tool is not on PATH" >&2; exit 1; }
done

node_version=$(tr -d 'v \n' < .nvmrc)
if [ "$(node --version 2>/dev/null)" != "v$node_version" ]; then
	node_dir=$(mise where "node@$node_version" 2>/dev/null) || {
		echo "Node $node_version is not installed: mise install node@$node_version" >&2
		exit 1
	}
	export PATH="$node_dir/bin:$PATH"
fi

if [ ! -d node_modules ]; then bun install --frozen-lockfile; fi

# Expo's build phase scans every package for modules and gives up after a fixed 5 s, which a laptop
# or a busy machine exceeds ("scan-modules timed out"). sed -i writes a new file, so bun's cache,
# which shares the original through a hard link, stays as it was.
for f in node_modules/.bun/expo-modules-autolinking@*/node_modules/expo-modules-autolinking/build/platforms/apple/moduleScanner.js; do
	if [ -f "$f" ]; then sed -i 's/timeout: 5000$/timeout: 60000/' "$f"; fi
done

if [ "$core" = 1 ]; then scripts/mobile-ios-sim-core.sh --device; fi
lib=apps/mobile/modules/wing-mobile-core/ios/libs/device/libwing_mobile_core.a
[ -s "$lib" ] || { echo "no embedded core at $lib: run without --no-core" >&2; exit 1; }

# pod install rewrites these two tracked files. Put them back at the end, unless they already
# carried changes of yours.
tracked=(apps/mobile/ios/WingDrive.xcodeproj/project.pbxproj apps/mobile/ios/WingDrive/Info.plist)
if git diff --quiet HEAD -- "${tracked[@]}"; then
	trap 'git -C "$root" checkout -q HEAD -- "${tracked[@]}"' EXIT
fi

# A host that exports CFLAGS with -march=native breaks the arm64 compile.
unset CFLAGS CXXFLAGS CPPFLAGS LDFLAGS
log=$root/target/ios-ipa/build.log
mkdir -p "$root/target/ios-ipa"
cd apps/mobile/ios
pod install

app=build/linux-device/Build/Products/Release-iphoneos/WingDrive.app
# The core comes in with `-l`, which the build does not track: without this the app keeps the old core.
if [ "$root/$lib" -nt "$app/WingDrive" ]; then rm -f "$app/WingDrive"; fi

# x86Sim's `xcodebuild` stand-in (Swift Build) cannot load Expo's macro plugin; `xcbuild` can.
echo "building the app, log in $log"
status=0
x86sim tool xcbuild -workspace WingDrive.xcworkspace -scheme WingDrive -configuration Release \
	-sdk iphoneos -derivedDataPath build/linux-device -jobs "${JOBS:-6}" \
	CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY="" build \
	> "$log" 2>&1 || status=$?
if [ "$status" -ne 0 ]; then
	grep -E '(^| )error:|\*\* BUILD' "$log" | head -50 >&2 || true
	exit "$status"
fi
test -x "$app/WingDrive"
# The build does not copy the pods' resource bundles again when only the .app lost them, and an app
# without them builds, signs and installs all the same.
resources="Pods/Target Support Files/Pods-WingDrive/Pods-WingDrive-resources.sh"
bundles=$(sed -n '/"Release" \]\]/,/^fi/s/.*install_resource ".*\/\([^/]*\.bundle\)"$/\1/p' "$resources")
[ -n "$bundles" ] || { echo "no resource bundles listed in $resources" >&2; exit 1; }
while read -r bundle; do
	[ -d "$app/$bundle" ] || {
		echo "$bundle is missing from the app: delete apps/mobile/ios/build/linux-device and build again" >&2
		exit 1
	}
done <<< "$bundles"

stage=$root/target/ios-ipa/stage
rm -rf "$stage" && mkdir -p "$stage/Payload"
cp -R "$app" "$stage/Payload/"
# Expo removes its dev launcher's local network keys from Release builds with PlistBuddy, which
# does not exist on Linux, so do the same here.
version=$(python3 - "$stage/Payload/WingDrive.app/Info.plist" <<'PY'
import plistlib
import sys

path = sys.argv[1]
with open(path, "rb") as f:
    plist = plistlib.load(f)
services = [s for s in plist.pop("NSBonjourServices", []) if "_expo._tcp" not in s]
if services:
    plist["NSBonjourServices"] = services
if "Expo Dev Launcher" in plist.get("NSLocalNetworkUsageDescription", ""):
    del plist["NSLocalNetworkUsageDescription"]
with open(path, "wb") as f:
    plistlib.dump(plist, f, fmt=plistlib.FMT_BINARY)
print(plist["CFBundleShortVersionString"])
PY
)
ipa=$root/target/ios-ipa/WingDrive-$version-ios-unsigned.ipa
rm -f "$ipa"
(cd "$stage" && zip -qry "$ipa" Payload)
rm -rf "$stage"
echo "$ipa"
