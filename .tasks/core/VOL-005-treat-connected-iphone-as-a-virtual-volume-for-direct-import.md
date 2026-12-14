---
id: VOL-005
title: "Import selected mobile files through a virtual volume"
status: To Do
assignee: bernardopg
parent: VOL-000
priority: Medium
tags: [feature, import, ios, volume, macos]
whitepaper: Section 4.10
milestone: M9
sprint: S18
last_updated: 2026-12-14
depends_on: [FSYNC-007]
---

## Outcome

Preserve mobile device identity and explicit selection. Keep the first flow read-only on the phone.

Prerequisites: [FSYNC-007](../core/FSYNC-007-two-host-fetch.md).

## Acceptance test

- [ ] Disconnect during import, reconnect and retry. Compare full digests, avoid duplicate imports and verify unchanged originals.

## Engineering notes and existing criteria

## Description

Implement a feature for the macOS build that detects a physically connected iPhone and presents it as a "virtual volume" within the WingDrive UI. This will allow users to browse photos and videos directly from the device and import them into a WingDrive Location without needing to use the system's Photos app.

## Implementation Notes

- [cite_start]The implementation must follow the design specified in **IPHONE_AS_VOLUME_DESIGN.md** [cite: 5561-5575].
- [cite_start]Use Apple's native **ImageCaptureCore** framework via an FFI bridge with the `objc2` crate for all device communication [cite: 5563-5564].
- [cite_start]The connected device should be represented as a temporary, virtual `Volume` in the `VolumeManager`[cite: 5569].
- [cite_start]Browsing should be **on-demand and ephemeral**, converting `ICCameraItem` objects into in-memory `Entry` objects on the fly[cite: 5570].
- [cite_start]The import process will be a new, dedicated **`ImportFromDeviceAction`** that uses the job system to stream file data from the device to the destination location [cite: 5570-5571].
- [cite_start]The application's `Info.plist` must be configured with the "Hardened Runtime" and "USB" entitlements[cite: 5568].

## Acceptance Criteria

- [ ] When an iPhone is connected to a Mac, it appears as a new, browsable volume in WingDrive.
- [ ] The contents of the iPhone's camera roll (photos and videos) are displayed correctly.
- [ ] A user can select items from the iPhone volume and import them into a standard WingDrive Location.
- [ ] The import operation shows progress and is resumable, like other WingDrive jobs.
