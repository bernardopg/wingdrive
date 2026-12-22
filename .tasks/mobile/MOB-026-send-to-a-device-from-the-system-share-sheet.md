---
id: MOB-026
title: "Send to a device from the system share sheet"
status: To Do
assignee: bernardopg
parent: NET-008
priority: Medium
milestone: M10
sprint: S09
tags: [mobile, android, ios, share-sheet, wingdrop]
last_updated: 2026-12-22
whitepaper: Section 6.4
depends_on: [MOB-022]
---

## Outcome

From Photos, Files or another app, the user shares to WingDrive, picks a device and returns.

Prerequisites: [MOB-022](MOB-022-send-accept-and-decline-drops-on-android-and-ios.md).

## Acceptance test

- [ ] On each phone, share one photo, ten photos and one document from another app. All arrive with matching digests.
- [ ] Sharing with the app closed works, and cancelling leaves no staged copy.
- [ ] A shared item larger than the free space is refused before copying.

## Current state

The Android main manifest has two intent filters and neither handles `SEND`. No iOS share extension is configured in `app.json`.

## Technical design

- Android: `SEND` and `SEND_MULTIPLE` filters that read content URIs while the permission lasts, then open the device picker.
- iOS: a share extension with a small memory budget. It copies to an App Group and opens the app. It does not start the core.
- The iPhone build is installed with a personal signing identity. Check that App Groups and an extension survive that signing
  before writing the extension. If they do not, ship Android first and record the iOS blocker here.

## Implementation steps

- [ ] Verify the iOS signing constraint with an empty extension
- [ ] Add the Android filters and the device picker
- [ ] Add the iOS extension and hand over through the App Group
- [ ] Clean staged files at every ending and at startup
