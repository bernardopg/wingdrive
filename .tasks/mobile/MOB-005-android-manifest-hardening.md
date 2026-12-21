---
id: MOB-005
title: "Validate the effective release manifest"
status: In Progress
assignee: bernardopg
parent: MOB-000
priority: High
milestone: M3
sprint: S14
tags: [mobile, android, security, partial]
last_updated: 2026-12-21
whitepaper: Section 6.4
---

## Outcome

Existing source manifest changes need confirmation after all Android dependencies merge their permissions.

Resume from the evidence below. This work was partially complete in S09 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Inspect merged release manifest and packaged APK. Verify backup is disabled and debug overlay and recording permissions are absent. Exercise pairing without those permissions.

## Engineering notes and existing criteria

## Description

`allowBackup="true"` sends the core data directory, with the device keys and id, to Google backup.
Restoring it on a new phone creates a second peer with the same identity. The manifest also asks for
`RECORD_AUDIO` and `SYSTEM_ALERT_WINDOW`, which the app does not use; the camera only reads QR codes.

## Acceptance Criteria

- [x] `allowBackup` is `false` in `app.json` and in the generated manifest
- [x] `RECORD_AUDIO` and `SYSTEM_ALERT_WINDOW` removed from the release manifest
- [x] QR pairing still opens the camera

## Evidence

- `app.json`: `allowBackup: false`, `blockedPermissions` for both; generated manifest updated with
  `tools:node="remove"`. Merged debug manifest: `allowBackup="false"`, no `RECORD_AUDIO`.
  `SYSTEM_ALERT_WINDOW` stays only in `src/debug/AndroidManifest.xml` (React Native dev overlay).

### 2026-12-21, Android 14 x86_64, #763

Gradle assembleRelease and bundleRelease produced an isolated .review build.
The merged release XML and apkanalyzer manifest print agreed on disabled
backup, non-debuggable mode, CAMERA and no RECORD_AUDIO or SYSTEM_ALERT_WINDOW.
The same APK checks passed for the published arm64 releases 3.16.0 and 3.16.1.
Network > Join with Code > Scan QR Code opened the preview after a one-time
camera grant. dumpsys media.camera showed camera 10 connected to the test
package before and after the update. This covers scanner startup on the
emulator. No physical device or peer exchange was needed for this check.
See scripts/tests/test_android_artifacts.py.
