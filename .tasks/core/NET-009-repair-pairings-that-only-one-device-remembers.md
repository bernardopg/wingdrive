---
id: NET-009
title: "Repair pairings that only one device remembers"
status: Done
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [networking, pairing, wingdrop, reliability]
last_updated: 2026-12-24
whitepaper: Section 4.5
depends_on: [NET-005]
---

## Outcome

When two devices disagree about being paired, both say so and offer a repair, instead of showing Connected and rejecting the drop.

Prerequisites: [NET-005](NET-005-wingdrop-paired-devices.md).

## Acceptance test

- [x] Remove the pairing record on one side only. The other side reports the mismatch within one connection attempt, with a repair action, and does not show a healthy state.
- [x] After the repair, a drop succeeds in both directions, and again after both cores restart.
- [x] A message from an unknown node cannot create, restore or change a pairing.

## Current state

Both devices keep `knownThere` for each pairing: what the other one last said about it. A device message from a node without
a pairing gets the typed answer `NotPaired` and changes nothing. The caller asks once more after 3 seconds, then reports
`knownThere: false`. The receiver lists the caller in `unpairedCallers`. Desktop, web, mobile and `wing network devices`
offer Pair Again, which is a normal pairing with confirmation on both sides. An unpaired device that was offline hears it on
its next connection.

A 3.17.0 peer has no typed answer. The core asks it about a drop that does not exist and reads the text of the refusal. That
is the only place that reads English, and no client does.

### How the iPhone lost its record

Not found. The pairing was replaced on 2026-12-22 and the logs of that day are not available. The code had six ways to lose or
hide a record. All six are fixed:

- A read error of the device list counted as an empty list, so a paired device got the answer "Unknown device".
- A change read all records and wrote them all back, which dropped every record that had failed to load.
- Two changes at the same time could lose one of them.
- A record that could not be stored after pairing was ignored, and the pairing was gone at the next start.
- A new pairing attempt overwrote a working pairing even when the attempt failed.
- An unreadable `device_key` file was replaced by a new key, which made every stored secret unreadable.

A seventh cannot be removed: the initiator stores the pairing before the joiner hears that it is complete, so a connection that
drops at that moment leaves one side paired. The next connection now reports it.

### Evidence for the acceptance test

- Mismatch, repair, drops both ways, restart, and unpairing while the peer is away:
  `a_pairing_only_one_side_remembers_is_reported_and_repaired` with two cores.
- A 3.17.0 peer that forgot the pairing: `a_peer_on_3_17_that_forgot_the_pairing_is_found_out`.
- An unknown node: `an_unknown_node_hears_it_is_not_paired_and_changes_nothing` and
  `an_unpaired_caller_is_listed_or_told_that_its_pairing_ended`.
- Storage: the tests in `core/src/service/network/device/persistence.rs`.
- Two real daemons on 2026-12-24. One was killed, and its data folder was put back to its state before the pairing.
  The other one reported the mismatch after 37 seconds, 30 of which are the timeout of the dead connections. With a normal
  restart instead of the kill it took 1.3 seconds. After Pair Again a
  drop arrived in both directions, and again after both restarted. The same run passed with 3.17.0 on the side that forgot.
  With 3.17.0 on the side that remembers, the pairing was repaired too, but its first drop within that timeout did not arrive.

## Technical design

- Return a typed rejection for an unknown peer. Clients must not match on English text.
- Keep the mismatch per peer (`paired_here`, `known_there`) and feed it to the health state of [NET-012](NET-012-give-each-device-one-steady-connection-state-with-a-severity.md).
- Repair is a new pairing with user confirmation on both sides. Reuse the existing pairing session and replace the old
  record under the same device ID.
- Repairing drops any trust grant ([NET-010](NET-010-trust-chosen-devices-to-send-without-a-prompt.md)), because the grant names the previous pairing.

## Implementation steps

- [x] Collect the paired-device records and pairing logs of the server and the iPhone before changing them, and record the cause or say it was not found
- [x] Reproduce the one-sided record with two isolated cores in an integration test
- [x] Add the typed rejection and the per-peer mismatch state, compatible with 3.17.0 peers that send the text only
- [x] Notify the peer on unpair, and reconcile on the next connection when it was offline
- [x] Expose the repair action in the desktop, mobile and CLI device views
