---
id: NET-017
title: "Verify Wingdrop in twelve directions on four devices"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S09
tags: [networking, wingdrop, testing, qa, devices]
last_updated: 2026-12-27
whitepaper: Section 4.5
depends_on: [NET-009, NET-010, NET-011, NET-013, NET-015, MOB-022, MOB-023, MOB-027, DESK-107]
---

## Outcome

Every ordered pair of the Linux desktop, Linux server, Android phone and iPhone delivers a verified file on one released version.

Prerequisites: [NET-009](NET-009-repair-pairings-that-only-one-device-remembers.md), [NET-010](NET-010-trust-chosen-devices-to-send-without-a-prompt.md), [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md), [NET-013](NET-013-continue-an-accepted-drop-after-a-network-change-or-restart.md), [NET-015](NET-015-receive-drops-on-a-server-without-a-screen.md), [MOB-022](../mobile/MOB-022-send-accept-and-decline-drops-on-android-and-ios.md), [MOB-023](../mobile/MOB-023-recover-drops-when-the-app-leaves-and-returns-to-the.md), [MOB-027](../mobile/MOB-027-keep-the-test-iphone-and-android-phone-controllable-for-qa.md), [DESK-107](../interface/DESK-107-handle-drops-and-devices-from-one-place-on-desktop-and-web.md).

## Acceptance test

- [ ] All twelve directions pass with the default prompt, and the received digest matches. Each result names the version, build source, OS and path kind.
- [ ] All twelve pass again with the receiver trusting the sender, and a third device is still prompted.
- [ ] The failure cases below pass in at least one desktop to phone and one phone to desktop direction for each phone.
- [ ] Repeating the completed drop creates a second name and never overwrites the first file.

## Current state

| Direction | 3.17.0 on 2026-12-22 | Release under test |
|---|---|---|
| Desktop to server | Passed | Pending |
| Desktop to Android | Failed: no receiving UI | Pending |
| Desktop to iPhone | Failed: no receiving UI | Passed on 3.19.0, prompted |
| Server to desktop | Passed | Pending |
| Server to Android | Failed: no receiving UI | Pending |
| Server to iPhone | Failed: `Unknown device`, then waiting after pairing again | Passed on 3.19.0, prompted |
| Android to desktop | Not tested | Pending |
| Android to server | Not tested | Pending |
| Android to iPhone | Not tested | Pending |
| iPhone to desktop | Not tested | Passed on 3.19.0, prompted |
| iPhone to server | Not tested | Passed on 3.19.0, prompted |
| iPhone to Android | Not tested | Pending |

### Mixed versions, 2026-12-22

Android build `5930a9d5b` (APK SHA-256 `bbc42f49592e914fb717d6f8db23fb97324e77c9d5a2282f8e6918393ae13fde`)
exchanged four distinct 1,048,593-byte fixtures with the 3.17.0 Linux desktop and server. All four SHA-256 comparisons passed.
The phone received both files with manual approval. The server offer was deferred and reopened. Each received file was
exported through Explorer to the desktop for comparison. The server file needed an app restart to appear in Explorer.
Both sends from Android used the document picker. The server accepted via the CLI and the desktop used its existing
global preference. This run tests compatibility and does not close the single-build matrix.

### iPhone, 2026-12-27, release 3.19.0

iPhone XS with iOS 18.7.12, a Linux desktop and the Linux server, all on 3.19.0. The digest of every file that arrived matched. The
photo and the server fixture were sent back from the received files in the app, and matched again.

| Case | Result |
|---|---|
| Prompt while the app is open | Under 0.9 s, seen in the Explorer, in Portuguese |
| Folder, accents and emoji in names | Passed |
| 60 MB | 3.9 s after accepting |
| Same name again | Passed: `lap-1 2.bin`, nothing overwritten |
| Decline | Passed: exit code 3 |
| App in background for 8 s | Passed: a system notification, and the offer when the app returns |
| App in background for 45 s | No notification. The sender says "Reaching iPhone", the device still shows as connected, and the offer arrives when the app returns |
| App closed and opened with an offer waiting | Passed |
| Empty file | Failed: the drop ends as failed, see [NET-018](NET-018-send-empty-files-with-wingdrop.md). Fixed in 3.20.0 |

Not tested with the iPhone: Android in both directions, a trusted sender, expiry, cancel by each side, a locked screen, a dropped
Wi-Fi, a full disk and the photo picker. Opening a received file is in [MOB-032](../mobile/MOB-032-open-and-export-files-on-the-iphone.md).

## Technical design

Failure cases: decline, expiry, cancel by each side, receiver app in background, receiver app closed, screen locked, Wi-Fi
dropped and restored, full destination, revoked permission, a name that already exists, a name with accents and emoji, a
folder, an empty file, and a source changed after the offer.

See the [device matrix procedure](../../docs/ci/wingdrop-device-matrix.md). Both Linux directions passed a second 3.17.0 run on 2026-12-22 with different 1,048,593-byte fixtures and verified hashes.

Each direction uses its own fixture, so an old file cannot pass for a new one. Take the received file from the location the
app shows to the user, not from the app's private storage. A simulator result is recorded as such and closes no row.

## Implementation steps

- [ ] Review and land the matrix harness (`prepare` and `verify` for each ordered pair)
- [ ] Run prompted drops, then trusted drops, then the failure cases
- [ ] Attach job IDs, digests and screenshots of the prompt and the result, without addresses, names of people or credentials
- [ ] Open a task for each failure and link it here. Do not mark a row by inference from its reverse
- [ ] Repeat the prompted matrix on the published artifacts

## Limits

Requires both physical phones, unlocked, on the test network. Windows and macOS are not among the four devices and stay unverified.
