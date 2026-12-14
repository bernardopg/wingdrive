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
last_updated: 2026-12-14
whitepaper: Section 6.4
---

## Outcome

Document a pinned native build path, provisioning prerequisites and separation from preview distribution.

## Acceptance test

- [ ] Run a clean simulator launch and a provisioned device launch where available. Mark missing real-device evidence explicitly.

## Engineering notes and existing criteria

## Description

iOS builds need Xcode, so they cannot run on the Linux workstation. Pick a Mac or EAS Build. EAS
needs an `eas-build-pre-install` hook that installs `rustup` and `aarch64-apple-ios`.

## Acceptance Criteria

- [ ] iOS dev client installed on a simulator or iPhone and loading JS from Metro
- [x] Steps recorded in `docs/core/mobile-development.mdx`
      (section "iOS": the dev client with `just dev-mobile-ios` on a Mac, EAS with the pre-install
      hook, and the `WingDrive iOS` workflow)

## State (2026-12-02)

Since 3.10.0 the `WingDrive iOS` workflow (`.github/workflows/ios.yml`) builds an unsigned `.ipa`
that SideStore or AltStore sign with a free Apple ID, and every release publishes
`WingDrive-<version>-ios-unsigned.ipa`. No record shows the dev client loading JavaScript from Metro
on a simulator or an iPhone, so the first criterion stays open. The macOS VM (macbox) now provides
iOS Simulators on this machine.
