---
id: NET-013
title: "Continue an accepted drop after a network change or restart"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S09
tags: [networking, wingdrop, resume, reliability]
last_updated: 2026-12-22
whitepaper: Section 4.5
depends_on: [NET-011, NET-012]
---

## Outcome

A phone that leaves Wi-Fi, locks or restarts continues an accepted drop from verified data, without asking again.

Prerequisites: [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md), [NET-012](NET-012-give-each-device-one-steady-connection-state-with-a-severity.md).

## Acceptance test

- [ ] Cut the connection at 10%, 50% and 95% of a 1 GiB file. After reconnecting, the drop completes with a matching digest and resends no more than one documented window.
- [ ] Kill each side once during a drop with several files. Completed files are not resent, and the interrupted one resumes or restarts by itself.
- [ ] Change a source file while the drop is paused. The drop refuses to join old and new content.
- [ ] A drop that cannot resume expires, releases its reserved names and removes its partial files.

## Current state

`WingdropSendJob` sets `RESUMABLE = false`, and accepted drops live in memory with a 30 min idle limit, so a restart on
either side loses them. The file protocol already writes to a staged partial and commits after verification.

## Technical design

- Persist accepted drops on the receiver: drop ID, sender and pairing, item list, reserved paths, bytes per file, expiry.
- Resume asks the receiver for its verified offset per file. The sender checks size, modification time and content
  identity before continuing.
- Consent covers the same drop ID, item list and pairing. Any difference is a new offer.
- Revoking trust or unpairing ends the drop at once.
- Retry with backoff while the offer is valid, and wake on the connection event of [NET-012](NET-012-give-each-device-one-steady-connection-state-with-a-severity.md).

## Implementation steps

- [ ] Specify the offset and identity exchange, with a version check so older peers restart the file
- [ ] Persist receiver state and clean it on every ending
- [ ] Make the sending job resumable and keep its progress across restarts
- [ ] Add fault tests for disconnects, kills, full disks and changed sources
- [ ] Document how long a paused drop is kept
