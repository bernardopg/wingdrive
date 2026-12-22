---
name: wingdrive-mobile-dev
description: Fast develop, run and debug loop for the WingDrive mobile app (apps/mobile, Expo + embedded Rust core) on Android, iOS and physical devices, including WebDriverAgent, UxPlay and WingDrop testing. Use when building, installing, running, testing, screenshotting or debugging the mobile app, when an APK rebuild feels slow, when the app crashes on launch, or when reading logcat for WingDriveCore panics.
---

# WingDrive mobile dev loop

The mobile app (`apps/mobile`) embeds the Rust core through JNI (`modules/wing-mobile-core`).
A release APK rebuilds Rust, runs R8 and bundles JS, which takes minutes. Never use
`assembleRelease` to iterate. Install the debug dev client once and reload JS from Metro.

Full reference: `docs/core/mobile-development.mdx`.

## Decide what to rebuild

- Changed `apps/mobile/src` or `packages/ts-client`: nothing to build. Metro Fast Refresh reloads it.
- Changed Rust (`modules/wing-mobile-core/core`, `core/`), Kotlin, `android/`, or a package with
  native code: run `just mobile-install-android [abi]`, then relaunch the app.
- Need real performance, LAN pairing or the camera: use a USB device, and a release build only for
  the final check.

## Select a device

Read the [device lab](references/device-lab.md) for T3 Device panel, Android and iOS simulators, macOS hosts, authorized physical iPhone control through WebDriverAgent, UxPlay mirroring, and private signing refresh. In T3 use the bound AgentDevice command for UI operations. Check the shipping build separately from Metro.

## Android loop

1. Select the target in T3. Export ANDROID_SERIAL for installs and logs.
2. On a development device use `just mobile-install-android x86_64` for the emulator or `just mobile-install-android arm64-v8a` for a matching handset. Never replace a signed release with a debug build on a phone that has user data.
3. Start `just dev-mobile`. For USB forward Metro using `adb -s "$ANDROID_SERIAL" reverse tcp:8081 tcp:8081`.
4. Open the installed bundle through the bound device session.

The ABI passed to Gradle must match the `.so` that `build.sh` produced (`WING_ANDROID_ABIS`).
A mismatch crashes at launch with `UnsatisfiedLinkError`.

## Debug

- JS errors and `console.log`: the Metro terminal output.
- Native and crash logs: `adb logcat -d -s WingDriveCore WingMobileCore ReactNativeJS AndroidRuntime`.
  Limit output to the test interval and selected serial.
- Rust panics at the JNI boundary log under the `WingDriveCore` tag.
- `FATAL EXCEPTION ... JavascriptException` is a JS error. Read the `ReactNativeJS` lines above it.
## Multi-device testing

1. Start a disposable desktop daemon: `wing --data-dir /tmp/wd-desk --instance mobilepair start`.
2. On the phone or emulator open the Network tab, tap Generate Code, then Generate Pairing Code.
3. Keep the QR and pairing words private. Join from the verified target with `wing ... network pair join` and check both device lists. A one-sided record can cause an Unknown device rejection.
4. Check all ordered pairs of the ThinkPad, server, Android and iPhone. Send uniquely named fixtures, verify the receiver's bytes and SHA-256, then remove only those fixtures. Distinguish queued, waiting for consent, accepted, moving bytes, completed, declined, cancelled, expired and unreachable. A zero percent sender alone cannot identify the failure.
5. Test manual approval first. Exercise trusted receipt only with permission for that peer. Verify revocation, app foreground recovery, stale offers, disk errors and duplicate names. Avoid writing credentials or pairing tokens to test reports.

## Gotchas

- Import navigation from `expo-router`, never `@react-navigation/*` (Expo Router 57 vendors it).
- Duplicate copies of `@tanstack/react-query`, `react` or `react-native` in the Bun tree break
  context at runtime ("No QueryClient set"). Check `bunx expo-doctor` duplicates.
- `apps/mobile/scripts/patch-svg.sh` uses macOS `sed -i ''`; it is not needed for Android.
- Use NDK `27.1.12297006` (`ANDROID_NDK_HOME`), the version React Native 0.86 expects.
- The emulator is behind NAT (`10.0.2.x`): LAN discovery and desktop pairing do not work there.

## iOS

On a Mac, build the dev client with `just dev-mobile-ios`; it can load JS from Metro on any
machine.

On Linux use the simulators skill to check availability. The embedded simulator core is built by `just mobile-ios-sim-core`. The physical iPhone needs a device IPA: `just mobile-ios-ipa` builds an unsigned one on Linux (`docs/core/mobile-development.mdx`, "Unsigned build for a device on Linux"); published ones come only from the `WingDrive iOS` workflow. Verify artifact origin, app ID, signing and installed version before testing. See the device lab for the authorized USB workflow.
