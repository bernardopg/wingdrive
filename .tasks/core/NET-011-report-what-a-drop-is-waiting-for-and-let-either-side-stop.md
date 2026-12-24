---
id: NET-011
title: "Report what a drop is waiting for and let either side stop it"
status: Done
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [networking, wingdrop, jobs, ux]
last_updated: 2026-12-24
whitepaper: Section 4.5
depends_on: [NET-005]
---

## Outcome

Sender and receiver see the same state: waiting for an answer, receiving, finished, declined, expired, cancelled or failed. Neither sees a bare 0%.

Prerequisites: [NET-005](NET-005-wingdrop-paired-devices.md).

## Acceptance test

- [x] Before the answer, each client shows the waiting state and the time left, not a percentage. Progress starts with the first accepted byte.
- [x] Decline, expiry, sender cancel, receiver cancel and an unreachable peer end in different typed results on both sides.
- [x] Cancelling on either side during a transfer stops the writes and leaves no partial file at the destination.
- [x] A client that connects late or misses events reads the current state from a query.

## Current state

Both devices keep the state of every drop in the core. `network.wingdrop.incoming` and `network.wingdrop.outgoing` list the active
drops and the last 50 that ended, each with its state, bytes and typed cause. The sender shows the deadline that the
receiver decides, and no progress before the receiver accepts. Events announce changes of state only. Bytes are read from the
queries, so a fast transfer does not flood the clients.

A drop is `completed` only when the received files and bytes equal the offer. Cancelling the job withdraws the offer or stops the
transfer, and the receiver removes what the drop wrote. If the receiver is out of reach, the sender keeps telling it for about three
minutes.

Evidence for the acceptance test:

- Two cores in one process, every ending: `both_sides_report_the_same_ending_of_a_drop` in `core/tests/network_rpc_test.rs`.
- Waiting state and time left on each client: `WingdropSend.test.tsx`, `Wingdrop.test.tsx`, `WingdropGate.test.tsx` and
  `wingdrop_lists_sent_drops_in_every_state` in the CLI.
- Two real daemons on 2026-12-24, this build with itself and with the released 3.17.0, in both directions: accept, decline,
  cancel by the sender before the answer, cancel by each side with 50 MB or more already written, and a receiver that was gone. Both sides named the same cause and no
  ending left a partial file. A gone receiver ended as `unreachable` after 40 seconds.

That run found a defect the task did not name: cancelling the job during a transfer ended as `transfer_failed` on both
devices, because the copy had already taken the signal. It now ends as `sender_cancelled`. When a 3.17.0 sender cancels in the
middle of a file, the receiver still shows `transfer_failed`: that version only says that the file failed.

## Technical design

- State machine for the receiver: `pending`, `receiving`, then one of `completed`, `declined`, `expired`, `cancelled`.
- The sending job carries a typed phase beside the generic progress. A client that does not know the phase still works.
- A drop is `completed` only when the received files and bytes equal the offer and every file passed verification.
- Expiry is decided by the receiver. The sender shows the deadline from the offer and does not run its own clock.
- The sweep that expires offers runs only while offers exist, so idle phones do no extra work.

## Implementation steps

- [x] Add the receiver states, received files and bytes, and a query for current and recent drops
- [x] Add the sender phase and typed failure reasons to the job output
- [x] Let the sender cancel through the job and tell the receiver, including when it disconnects
- [x] Compare the received set with the offer before reporting success
- [x] Emit events on state changes and rate-limit progress events
- [x] Test all endings with two in-process cores, plus one 3.17.0 peer for compatibility
