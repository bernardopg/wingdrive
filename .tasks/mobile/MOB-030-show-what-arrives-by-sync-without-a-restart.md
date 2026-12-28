---
id: MOB-030
title: "Show what arrives by sync without a restart"
status: To Do
assignee: bernardopg
priority: Medium
milestone: M3
sprint: S11
tags: [mobile, sync, ui, bug, partial]
related_tasks: [LSYNC-027, WATCH-010]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0:

- **Android (Moto G7):** after pairing, the volumes and locations of the other devices were in the database of the phone, and the overview still said "0 volumes". They showed up only after the app was closed and opened again.
- **iOS (simulator):** in the pairing screen the keyboard covers the "Join" button until the keyboard is dismissed.
- **iPhone XS:** the keyboard covers "Join" there too. A location that was added on the computer showed up in the overview within 15 seconds without a restart. The first arrival after pairing could not be judged, because the test tool restarted the app.

## Implementation Steps

- [x] Refresh the overview and Browse when volumes, locations or devices arrive by sync
- [x] Keep the button of the pairing screen above the keyboard

## Acceptance Criteria

- [ ] The volumes and locations of a device that was just paired show up without a restart
- [x] "Join" is visible and works while the keyboard is open, on Android and iOS

## Evidence

2026-12-27, iPhone XS with a build of this change: with the keyboard open, "Join" ends at 414 points and the keyboard starts at 521.

2026-12-27, Moto G7 with Android 15 and the final build: with the keyboard open, "Join" is above it and works, and the keyboard no longer corrects the words.

## Waiting for

A phone and another device that never met, because the first arrival after a pairing is the open case. The four devices of the owner are paired already.
