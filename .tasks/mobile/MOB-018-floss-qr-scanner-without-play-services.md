---
id: MOB-018
title: "Pair Android devices without Play Services"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M3
sprint: S14
tags: [mobile, android, f-droid, dependencies, partial]
related_tasks: [DIST-006, DIST-007, MOB-019]
last_updated: 2026-12-22
whitepaper: Section 6.4
---

## Outcome

Provide a local QR decoding path and a manual fallback when camera access is unavailable.

## Acceptance test

- [ ] Scan a valid invitation on a device without Google services. Reject expired codes and recover from camera denial without losing the session.

## Engineering notes and existing criteria

## Description

Android previously included the Play Services code scanner, ML Kit barcode
scanning and a document scanner through Expo Camera. The app only reads QR
invitations. Excluding Expo Camera from Android autolinking removes the whole
dependency, including its document scanner, across native builds and prebuild.
iOS still uses Expo Camera.

## Implementation Steps

- [x] Remove the unused Android document scanner in native builds and after Expo prebuild.
- [x] Replace the Android ML Kit barcode path with ZXing on CameraX frames in all builds.
- [x] Check that the Gradle dependency tree of `:app:releaseRuntimeClasspath` has no `com.google.android.gms`, `com.google.mlkit` or `com.google.firebase`
- [x] Add that check to the Android CI job so the dependencies do not come back

## Acceptance Criteria

- [x] Pairing by QR code works on a phone without Google Play Services (emulator image without Google APIs)
- [x] `./gradlew :app:dependencies` lists no Play Services, ML Kit or Firebase artifact

## Evidence 2026-12-21

Expo autolinking on Android resolved PairingCameraModule and excluded expo-camera.
The release runtime dependency check passed. The five Kotlin tests include a
real QR encoded into a padded camera frame with a short final row. All ten
pairing logic and panel tests passed, including a denied camera request, camera
startup failure with preserved manual input, duplicate scans and a daemon error
for an expired invitation. The QR payload carries no expiry field. The remote
session determines whether the invitation is still valid.

On Android 16 AOSP x86_64 (default image without Google APIs), the release
variant with application ID suffix .review opened My Library and Network.
Denying camera access returned to the manual form. Retrying with a one-time
grant opened CameraX. The emulator supplied its checkerboard instead of the
test invitation, so end-to-end pairing remains open. The captured preview
segments measured 7 to 9 fps in sim-fps. This does not establish 60 fps.

## Planning review, 2026-12-22

The QR criterion is met by the physical-device record in `docs/ci/m3-m4-audit.md`: a Moto G7 with Android 15 and no Play Services
scanned the code of a Linux daemon, and both sides stored the pairing. That was a local ARM64 QA build. The acceptance test
stays open: rejecting an expired code and recovering from a denied camera were not run on a device without Google services.
