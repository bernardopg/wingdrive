---
id: MOB-005
title: "Validate the effective release manifest"
status: To Do
assignee: bernardopg
parent: MOB-000
priority: High
milestone: M3
sprint: S14
tags: [mobile, android, security, partial]
last_updated: 2026-12-14
whitepaper: Section 6.4
---

## Outcome

Existing source manifest changes need confirmation after all Android dependencies merge their permissions.

Resume from the evidence below. This work was partially complete in S09 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Inspect merged release manifest and packaged APK. Verify backup is disabled and debug overlay and recording permissions are absent. Exercise pairing without those permissions.

## Engineering notes and existing criteria

## Description

`allowBackup="true"` sends the core data directory, with the device keys and id, to Google backup.
Restoring it on a new phone creates a second peer with the same identity. The manifest also asks for
`RECORD_AUDIO` and `SYSTEM_ALERT_WINDOW`, which the app does not use; the camera only reads QR codes.

## Acceptance Criteria

- [x] `allowBackup` is `false` in `app.json` and in the generated manifest
- [x] `RECORD_AUDIO` and `SYSTEM_ALERT_WINDOW` removed from the release manifest
- [ ] QR pairing still opens the camera

## Evidence

- `app.json`: `allowBackup: false`, `blockedPermissions` for both; generated manifest updated with
  `tools:node="remove"`. Merged debug manifest: `allowBackup="false"`, no `RECORD_AUDIO`.
  `SYSTEM_ALERT_WINDOW` stays only in `src/debug/AndroidManifest.xml` (React Native dev overlay).
- Pending: QR pairing camera check on the Moto G7.
