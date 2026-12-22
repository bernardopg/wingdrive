---
id: MOB-010
title: "Make iOS development builds repeatable"
status: To Do
assignee: bernardopg
parent: MOB-000
priority: Medium
milestone: M3
sprint: S14
tags: [mobile, ios]
last_updated: 2026-12-22
whitepaper: Section 6.4
---

## Outcome

Document a pinned native build path, provisioning prerequisites and separation from preview distribution.

## Acceptance test

- [ ] Run a clean simulator launch and a provisioned device launch where available. Mark missing real-device evidence explicitly.

## Engineering notes and existing criteria

## Description

Apple ships Xcode only for macOS: pick a Mac or EAS Build. Since 2026-12-15 the simulator build also
runs on the Linux workstation through x86Sim (`docs/core/mobile-development.mdx`, "iOS Simulator on
Linux"). EAS
needs an `eas-build-pre-install` hook that installs `rustup` and `aarch64-apple-ios`.

## Acceptance Criteria

- [x] iOS dev client installed on a simulator or iPhone and loading JS from Metro
      (2026-12-15, Linux: arm64 simulator of iOS 27.2 under x86Sim 0.14.0. `scripts/mobile-ios-sim-core.sh`
      built the core in 15 minutes, `x86sim dev run apps/mobile` built and installed the dev client, and
      it loaded the Metro bundle, 5872 modules, and drew the library overview with the embedded core.
      The SDK came from Xcode 26.6, so `expo-dev-launcher` needed a one-line local change; a clean run
      waits for the Xcode 27 SDK)
- [x] Steps recorded in `docs/core/mobile-development.mdx`
      (section "iOS": the dev client with `just dev-mobile-ios` on a Mac, EAS with the pre-install
      hook, and the `WingDrive iOS` workflow)

## State (2026-12-22)

`just mobile-ios-ipa` builds the Release app for a physical iPhone on the Linux workstation through
x86Sim 0.18.0 with the SDK of Xcode 27.3 and no change to tracked sources. The run on this branch took 13
minutes with the core already built. A free Apple ID signed the 3.17.0 `.ipa`, and it installed over
the published 3.17.0 on an iPhone. The app was not opened there, so the provisioned device launch
stays open, as does a clean simulator launch of the dev client with the Xcode 27 SDK.

## State (2026-12-15)

The dev client builds on Linux and runs on x86Sim's arm64 iOS 27.2 simulator, loading JavaScript from
Metro. Open: the same run with the Xcode 27 SDK, without the local change, and a provisioned device.

## State (2026-12-02)

Since 3.10.0 the `WingDrive iOS` workflow (`.github/workflows/ios.yml`) builds an unsigned `.ipa`
that SideStore or AltStore sign with a free Apple ID, and every release publishes
`WingDrive-<version>-ios-unsigned.ipa`. No record shows the dev client loading JavaScript from Metro
on a simulator or an iPhone, so the first criterion stays open. The macOS VM (macbox) now provides
iOS Simulators on this machine.
