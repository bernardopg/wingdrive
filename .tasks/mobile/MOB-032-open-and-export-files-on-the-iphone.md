---
id: MOB-032
title: "Open and export files on the iPhone"
status: Done
assignee: bernardopg
priority: High
milestone: M10
sprint: S11
tags: [mobile, ios, wingdrop]
related_tasks: [MOB-022, MOB-007]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0 on an iPhone XS with iOS 18.7.12.

A file that arrives on an iPhone cannot leave the app:

- Tapping it does nothing. The menu has Send with Wingdrop, Copy, Move, Rename and Delete. "Open" is missing, because the iOS module has no `openFile` and `canOpenFiles` is false.
- Received files go to `Library/Application Support/WingDriveData/Wingdrop`. The Files app shows only the Documents folder, so they are not there. The offer says "Saved in Wingdrop", which the user cannot find outside the app.

MOB-022 asks for the Documents folder and for a file that opens from the Files app.

## Implementation Steps

- [x] Receive into `Documents/Wingdrop` on iOS, and move the files that are already in the old folder
- [x] Add "Open" with Quick Look and "Share" with the system sheet
- [x] Say something when a file of another device is tapped, which cannot open on the phone
- [x] Ask for permission to add to the photo library. Without `NSPhotoLibraryAddUsageDescription`, iOS leaves "Save Image" out of the share sheet

## Acceptance Criteria

- [x] A received photo opens in the app, can be saved to Photos and shows up in the Files app
- [x] Files received before the update are still there

## Evidence

2026-12-27, iPhone XS with iOS 18.7.12 and a build of this change:

- A photo and a text sent from the Thinkpad open in Quick Look, and "Share" opens the system sheet with "Save to Files".
- The files from before the update are in `Documents/Wingdrop`.
- A file of the Homelab answers with a message that says where it is.
- "Save Image" was missing from the share sheet. In the final build it is there. The last tap was left out, because it adds a test picture to the photo library of the owner.
- The Files app shows the folder WingDrive, and in it Wingdrop with the five received files.
