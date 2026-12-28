---
id: MOB-022
title: "Send, accept and decline drops on Android and iOS"
status: In Progress
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [mobile, android, ios, wingdrop]
last_updated: 2026-12-27
whitepaper: Section 6.4
depends_on: [NET-005]
---

## Outcome

The phone shows an offer from any screen and lets the user accept, decline or choose the folder. It also sends files from the Explorer and the system picker.

Prerequisites: [NET-005](../core/NET-005-wingdrop-paired-devices.md).

## Acceptance test

- [ ] On a physical Android phone and a physical iPhone, accept one drop and decline another. The accepted file opens from the system Files app and the declined one writes nothing.
- [ ] Send one photo, one document and several files from each phone to a computer, with matching digests.
- [ ] An offer that arrives on any screen appears within 2 s while the app is open. Several offers queue, and closing the sheet does not decline by accident.
- [ ] Portuguese, English, large text, screen reader labels and the back gesture work on the offer and progress sheets.

## Current state

Version 3.17.0 had no mobile prompt. In PR #776, the app subscribes at the navigator, refreshes offers on resume and
supports the file picker, Explorer and device actions. The physical Android check covered a prompt, deferral, review,
acceptance, refusal, sending and a round trip with matching bytes. See NET-017 for builds and remaining directions.
A second arrival exposed a stale directory listing. The reproducer is in `.tasks/testing/BUGS.md`.

On 2026-12-27 a real iPhone with 3.19.0 accepted and declined drops and sent files from the Explorer with matching digests (table in
NET-017). With 3.20.0 an accepted
file is in the Files app of the iPhone ([MOB-032](MOB-032-open-and-export-files-on-the-iphone.md)), and assistive technology can read the action sheets
([MOB-033](MOB-033-fix-what-the-iphone-check-found-in-the-screens.md)). For the first criterion the Android phone still has to open an accepted file from its
own Files app.

## Technical design

- Mount the offer sheet once at the root layout, fed by the drop query of [NET-011](../core/NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md) and refreshed by events.
- Destination: on Android, a folder the user can reach (Downloads by default) under the permissions the app has. On iOS, the
  app's Documents folder, which `UIFileSharingEnabled` already exposes in Files. `destination_root` relies on `dirs`, whose
  answer on both platforms must be checked first.
- Copy picked files to a staging folder when the picker gives temporary access, check free space first and delete the copy at
  every ending, including the next start after a crash.
- The sheet shows device, file count, total size, first names, destination and time left. Trust is offered with its warning
  ([NET-010](../core/NET-010-trust-chosen-devices-to-send-without-a-prompt.md)) and is never preselected.

## Implementation steps

- [ ] Check and fix the default destination on both platforms in the core or the native bridge
- [ ] Build the offer, progress and result sheets with the states of [NET-011](../core/NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md)
- [ ] Add send from the file actions, the device row and the document and photo pickers
- [ ] Handle denied permissions, low space and files that vanish from the picker
- [ ] Add logic and component tests, then run on both phones
- [ ] Record the flow on both phones and check for dropped frames
