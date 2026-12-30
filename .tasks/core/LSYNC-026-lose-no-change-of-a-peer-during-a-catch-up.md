---
id: LSYNC-026
title: "Lose no change of a peer during a catch-up"
status: To Do
assignee: bernardopg
parent: LSYNC-000
priority: High
milestone: M7
sprint: S10
tags: [sync, network, bug]
related_tasks: [LSYNC-009, LSYNC-024, SHARE-002, SHARE-003]
last_updated: 2026-12-30
---

## Description

SHARE-002 read the sync code and found three defects. All three were confirmed in the code on 2026-12-26 and none was reproduced with devices:

- A log entry of a model that this version does not know fails the whole catch-up with that peer, again and again (`core/src/service/sync/backfill.rs`). Once SHARE-003 can create a grant, a device on 3.18 or older stops catching up until it updates. So the release that skips unknown models has to come before the release that ships SHARE-003.
- The catch-up asks a peer for changes after the greatest clock received from any peer (`core/src/service/sync/peer.rs`). A change that one peer made offline is skipped when another peer already sent a newer one. It arrives with the full reconciliation, by default after 7 days.
- `HLC::generate` goes back when the clock of the computer goes back (`core/src/infra/sync/hlc.rs`), and `docs/core/library-sync.mdx` says that it does not. A change made then sorts before older ones and can lose against them.

## Implementation Steps

- [x] Skip an entry of an unknown model, keep it for a later version, and go on with the rest
- [x] Ask each peer for what this device has not received from that peer
- [x] Never give a clock value that is not greater than the last one

## Acceptance Criteria

- [x] A device that does not know a model still receives every other change of the same batch, and gets the skipped ones after an update
- [x] With three devices, a change made offline arrives at the next connection, also when another peer already sent newer changes
- [x] A change made after the clock went back wins over the older change of the same record
- [ ] The first item is in a published release before a release can create a public share

## Evidence

#851, merged on 2026-12-28 as `b34972a7b`. Each device numbers its log in the order in which entries arrive, and a peer asks from the number where it stopped. A clock never goes back and follows a peer at most 24 hours ahead.

- `core/tests/sync_catch_up_test.rs` holds one case for each defect. Each failed on the code before: the unknown model, the change made offline while another peer sent a newer one, the change that waits for a missing record, the library that came back from a backup, and the peer in a wrong year.
- An unknown change stays in the log, up to 50,000 changes and 64 MB. Beyond that the model is marked, and after the update the device asks each peer once for the full state.
- Together with the limits of #850 no answer that carries a position is cut. The review found that a plain merge of the two would have lost changes.

- On 2026-12-30 two Linux daemons with separate data directories paired and shared a library on 3.20.0 in an isolated network. The first restarted on 3.21.0 while the second kept running 3.20.0. After the first became manager and kept the second as editor, it received the tag the second had created while the first was offline.
- The 3.20.0 peer received both a live change and a tag created while it was offline. After upgrading that peer to 3.21.0, we matched the manager codes, accepted the request and synced another tag. Each tag kept its ID. The three-peer and unknown-model cases above ran in Rust tests.

The release still needs to precede public sharing. [LSYNC-030](LSYNC-030-send-the-whole-state-of-a-library.md) covers the size of the full state and the waiting records.
