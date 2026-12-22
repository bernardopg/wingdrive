---
id: NET-011
title: "Report what a drop is waiting for and let either side stop it"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [networking, wingdrop, jobs, ux]
last_updated: 2026-12-22
whitepaper: Section 4.5
depends_on: [NET-005]
---

## Outcome

Sender and receiver see the same state: waiting for an answer, receiving, finished, declined, expired, cancelled or failed. Neither sees a bare 0%.

Prerequisites: [NET-005](NET-005-wingdrop-paired-devices.md).

## Acceptance test

- [ ] Before the answer, each client shows the waiting state and the time left, not a percentage. Progress starts with the first accepted byte.
- [ ] Decline, expiry, sender cancel, receiver cancel and an unreachable peer end in different typed results on both sides.
- [ ] Cancelling on either side during a transfer stops the writes and leaves no partial file at the destination.
- [ ] A client that connects late or misses events reads the current state from a query.

## Current state

`core/src/ops/network/wingdrop/job.rs` reports progress `0.0` with "Waiting for {receiver} to accept" for up to five
minutes, and clients render it as 0%. `network.wingdrop.cancel` covers incoming drops only. `network.wingdrop.pending`
lists unanswered offers, not active or ended ones.

An uncommitted change for this task was present in the shared checkout on 2026-12-22. It has no review, test record or merge yet, so nothing here is checked.

## Technical design

- State machine for the receiver: `pending`, `receiving`, then one of `completed`, `declined`, `expired`, `cancelled`.
- The sending job carries a typed phase beside the generic progress. A client that does not know the phase still works.
- A drop is `completed` only when the received files and bytes equal the offer and every file passed verification.
- Expiry is decided by the receiver. The sender shows the deadline from the offer and does not run its own clock.
- The sweep that expires offers runs only while offers exist, so idle phones do no extra work.

## Implementation steps

- [ ] Add the receiver states, received files and bytes, and a query for current and recent drops
- [ ] Add the sender phase and typed failure reasons to the job output
- [ ] Let the sender cancel through the job and tell the receiver, including when it disconnects
- [ ] Compare the received set with the offer before reporting success
- [ ] Emit events on state changes and rate-limit progress events
- [ ] Test all endings with two in-process cores, plus one 3.17.0 peer for compatibility
