---
id: NET-008
title: "Send files between any two paired devices with Wingdrop"
status: To Do
assignee: bernardopg
parent: NET-000
priority: High
milestone: M10
sprint: S09
tags: [epic, networking, wingdrop, desktop, mobile, cli, server]
last_updated: 2026-12-27
whitepaper: Section 4.5
depends_on: [NET-005]
---

## Outcome

A person picks files on any of their devices, picks another one and gets the files there. The receiver answers once per drop, or once per device after choosing to trust it. Every client says what the drop is waiting for.

Prerequisites: [NET-005](NET-005-wingdrop-paired-devices.md).

## Acceptance test

- [ ] Every child task is Done with its own evidence, and [NET-017](NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md) records twelve verified directions on one released version.
- [ ] A user guide in `docs/core/` covers consent, trusted devices, destinations, headless use and failure messages, and matches the released clients.

## Current state

[NET-005](NET-005-wingdrop-paired-devices.md) delivered the paired protocol and the desktop prompt, and [NET-003](NET-003-wingdrop-protocol.md) the one-time transfer between unpaired
computers. Version 3.17.0 had no Wingdrop screen in the mobile app, so a drop to a phone could only expire.

Since 3.18.0 both phones send, accept and decline. On 3.19.0 the four directions between the iPhone and the two Linux
devices passed. 3.20.0 adds empty files, pairing by the words alone and received files in the Files app of the iPhone. Still
open: the six directions with the Android phone and the two between the Linux devices on one current version, then all
twelve with a trusted sender ([NET-017](NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md)), the return from the background ([MOB-023](../mobile/MOB-023-recover-drops-when-the-app-leaves-and-returns-to-the.md)) and
the speed ([NET-016](NET-016-measure-wingdrop-throughput-and-remove-the-largest-cost.md)).

Runtime check of 3.17.0 on 2026-12-22, reported by the coordinating session (one small file per direction; the
completed files matched by SHA-256):

| From \ To | Linux desktop | Linux server | Android phone | iPhone |
|---|---|---|---|---|
| Linux desktop | n/a | Passed | No answer possible | No answer possible |
| Linux server | Passed | n/a | No answer possible | Rejected: `Unknown device` |
| Android phone | Not tested | Not tested | n/a | Not tested |
| iPhone | Not tested | Not tested | Not tested | n/a |

Two directions passed, four failed and six were never tried. A 38.9 KB file sent from the desktop to the iPhone stayed
at 0% for 5 min 5 s and ended with `iPhone did not answer in time`.

## Technical design

| Track | Tasks | Window |
|---|---|---|
| Identity, consent and state in the core | [NET-009](NET-009-repair-pairings-that-only-one-device-remembers.md), [NET-010](NET-010-trust-chosen-devices-to-send-without-a-prompt.md), [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md), [NET-012](NET-012-give-each-device-one-steady-connection-state-with-a-severity.md) | S08 |
| Phones | [MOB-022](../mobile/MOB-022-send-accept-and-decline-drops-on-android-and-ios.md), [MOB-023](../mobile/MOB-023-recover-drops-when-the-app-leaves-and-returns-to-the.md), [MOB-024](../mobile/MOB-024-stop-the-network-tab-from-flickering-on-every-refresh.md), [MOB-027](../mobile/MOB-027-keep-the-test-iphone-and-android-phone-controllable-for-qa.md) | S08 |
| Desktop and web | [DESK-107](../interface/DESK-107-handle-drops-and-devices-from-one-place-on-desktop-and-web.md) | S08 |
| Interruption, records and headless use | [NET-013](NET-013-continue-an-accepted-drop-after-a-network-change-or-restart.md), [NET-014](NET-014-keep-a-private-history-of-drops-with-their-results.md), [NET-015](NET-015-receive-drops-on-a-server-without-a-screen.md), [CLI-011](CLI-011-drive-a-complete-drop-from-the-command-line.md) | S09 |
| Device profile and share sheet | [MOB-025](../mobile/MOB-025-open-a-device-profile-with-status-settings-and-quick-actions.md), [MOB-026](../mobile/MOB-026-send-to-a-device-from-the-system-share-sheet.md) | S09 |
| Speed and closure | [NET-016](NET-016-measure-wingdrop-throughput-and-remove-the-largest-cost.md), [NET-017](NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md) | S09 |

What to borrow, checked against the public documentation on 2026-12-22:

- [LocalSend protocol](https://github.com/localsend/protocol): metadata goes first and the receiver may accept all, part
  or none; each file has its own token; uploads may run in parallel; an optional SHA-256 is verified on receipt. It
  documents no resume.
- [Taildrop](https://tailscale.com/kb/1106/taildrop): only the user's own devices, sending from the system share sheet, a
  notification on arrival, `file cp` and `file get` on Linux, and a retry that continues for about an hour except when
  the receiver runs macOS or iOS.

Wingdrop keeps its own rules: identity comes from the pairing, never from a name in the message; a trusted device skips
the prompt and gains nothing else; writes stay limited to the reserved paths.

## Implementation steps

- [ ] Finish the S08 tracks and decide whether they justify a patch release before S09
- [ ] Finish the S09 tracks on that build
- [ ] Write the user guide and link it from `docs/core/networking.mdx`
- [ ] Close with [NET-017](NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md) on the published artifacts, not on local builds

## Limits

Unpaired transfers stay in [NET-003](NET-003-wingdrop-protocol.md). Sharing with other people belongs to [SHARE-000](SHARE-000-public-shares-epic.md), and offline relay delivery to [CLOUD-002](CLOUD-002-relay-server.md).
