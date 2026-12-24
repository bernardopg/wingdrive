---
id: NET-014
title: "Keep a private history of drops with their results"
status: Done
assignee: bernardopg
parent: NET-008
priority: Medium
milestone: M10
sprint: S09
tags: [networking, wingdrop, history, privacy]
last_updated: 2026-12-24
whitepaper: Section 7
depends_on: [NET-011]
---

## Outcome

The user finds what arrived, from whom, where it was saved and what failed, after closing the app.

Prerequisites: [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md).

## Acceptance test

- [x] Send, receive, decline, cancel and fail one drop each, restart and find five correct entries on each device.
- [x] A partial drop lists the files that arrived and the ones that did not, and can send only the missing ones.
- [x] Clearing the history removes the entries and no file. History is never synced to another device.

## Current state

Done on 2026-12-24.

- Each device writes one summary and one list of files per ended drop to `<data dir>/wingdrop/history`, readable by its own user only.
  It keeps 500 drops for 90 days.
- A drop that is going on has a file in `wingdrop/open`. One that nothing continues after a crash ends as `interrupted` at the next start.
- `network.wingdrop.history`, `history_files`, `retry` and `clear_history` serve desktop, web, mobile and `wing network wingdrop`.
- Files that arrived before a failure now stay on the receiver. A drop that someone stops still removes everything.
- A retry offers only the missing files and names the failed drop, so the receiver puts them into the same folder. It asks for consent again.
- Mobile keeps the copies of picked files of a failed drop until the next app start. A retry after that needs a new pick.

### Evidence for the acceptance test

| Case | Result |
| --- | --- |
| Completed, declined, cancelled, expired and failed, then both cores restarted | Five entries on each device, with the same results and causes |
| Folder of three files, one unreadable while it is sent | One arrived and two are missing on both devices. The retry sends two, into the same folder, and leaves the first alone |
| Clear on one device | No entry left there, received files untouched, the other device keeps its own |
| Same flow in the browser, English and Portuguese, wide and narrow | 12 checks each. No second retry is offered after the first |

`both_devices_remember_their_drops_and_send_what_is_missing` in `core/tests/network_rpc_test.rs` runs the first three. The history has
no access to a library database, so sync never sees it. File names are not in `info` logs.

## Technical design

- Store a bounded history on the device, outside the synced library data: direction, peer, times, result, counts,
  destination and per-file outcome. Suggested limit: 500 drops or 90 days, whichever comes first.
- Do not store contents or previews. Keep file names out of `info` logs.
- Opening an entry reveals the file when it still exists, and says when it was moved or deleted.

## Implementation steps

- [x] Add storage with the limit, and a paged query
- [x] Record both directions at every ending, including crashes found at startup
- [x] Add retry of the missing files and clear history
- [x] Show the history in desktop, mobile and CLI
