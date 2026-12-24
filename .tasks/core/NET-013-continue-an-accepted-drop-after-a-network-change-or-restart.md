---
id: NET-013
title: "Continue an accepted drop after a network change or restart"
status: Done
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S09
tags: [networking, wingdrop, resume, reliability]
last_updated: 2026-12-24
whitepaper: Section 4.5
depends_on: [NET-011, NET-012]
---

## Outcome

A phone that leaves Wi-Fi, locks or restarts continues an accepted drop from verified data, without asking again.

Prerequisites: [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md), [NET-012](NET-012-give-each-device-one-steady-connection-state-with-a-severity.md).

## Acceptance test

- [x] Cut the connection at 10%, 50% and 95% of a 1 GiB file. After reconnecting, the drop completes with a matching digest and resends no more than one documented window.
- [x] Kill each side once during a drop with several files. Completed files are not resent, and the interrupted one resumes or restarts by itself.
- [x] Change a source file while the drop is paused. The drop refuses to join old and new content.
- [x] A drop that cannot resume expires, releases its reserved names and removes its partial files.

## Current state

An accepted drop goes on by itself after a cut, a crash or a restart of either device. `docs/core/networking.mdx`, section "Continue
after a lost connection", describes the exchange, the journal and the limits.

- The receiver keeps a journal per accepted drop in `<data dir>/wingdrop/incoming`: pairing, items, reserved paths, partial files and
  files that landed (`core/src/service/wingdrop/resume.rs`).
- The sending job is resumable (`core/src/ops/network/wingdrop/job.rs`). It asks for the state of a file with `Resume`, compares the
  digest of up to 1 MiB before the offset with its own file, and sends the rest.
- Both devices show `paused` meanwhile. A drop is kept for 24 hours without the other device.
- A receiver on 3.17 or older does not announce `can_resume`. The drop then ends at the cut, as before.

### Evidence for the acceptance test

Two debug daemons in two network namespaces joined by a virtual cable of 800 Mbit/s, on 2026-12-24. Cuts take the link down. The counters of the
link give the bytes sent.

| Case | Result |
| --- | --- |
| 1 GiB, no cut | 1579.4 MiB on the wire, SHA-256 matches |
| Cut at 10%, 50%, 95% | +0.0, -0.9 and +1.6 MiB against no cut. Moving 0.8 to 2.3 s after the link was back |
| All three cuts in one drop | +6.9 MiB, SHA-256 matches |
| Receiver, then sender killed at 45% of eight files | The three files that had landed keep inode and time. The others arrive without an answer |
| Source changed while paused, sender running and stopped | `source_changed` on both devices, nothing left in the inbox |
| Sender away for more than 24 hours | The receiver removed the partial, the reserved name and the journal at its next start |
| Destination fills up | `transfer_failed` on both devices, only the other file stays in the folder |
| Receiver on 3.17 | A 5 second cut is survived by the connection, a longer one ends the drop with `unreachable` |

`network_rpc_test` repeats the restart of either device and the changed source with two cores. The unit tests in `resume.rs` cover the journal, wrong
digests, gaps and stale attempts.

### Found on the way

- After a crash of the other device, new connections to it hung for 30 seconds each, because iroh 1.7.0 keeps using the dead path
  (n0-computer/iroh#4600). `liveness::dial` closes the dead connections and dials again. Remove it when iroh fixes the issue.
- A pairing code never appeared without internet, because the daemon waited for a relay. It now waits for 10 seconds at most.
- The file protocol sends about 1.5 bytes for every byte of a file, with or without a cut. It encodes the content as an array of numbers.
  [NET-016](NET-016-measure-wingdrop-throughput-and-remove-the-largest-cost.md) covers it.

## Technical design

- Persist accepted drops on the receiver: drop ID, sender and pairing, item list, reserved paths, bytes per file, expiry.
- Resume asks the receiver for its verified offset per file. The sender checks size, modification time and content
  identity before continuing.
- Consent covers the same drop ID, item list and pairing. Any difference is a new offer.
- Revoking trust or unpairing ends the drop at once.
- Retry with backoff while the offer is valid, and wake on the connection event of [NET-012](NET-012-give-each-device-one-steady-connection-state-with-a-severity.md).

## Implementation steps

- [x] Specify the offset and identity exchange, with a version check so older peers restart the file
- [x] Persist receiver state and clean it on every ending
- [x] Make the sending job resumable and keep its progress across restarts
- [x] Add fault tests for disconnects, kills, full disks and changed sources
- [x] Document how long a paused drop is kept
