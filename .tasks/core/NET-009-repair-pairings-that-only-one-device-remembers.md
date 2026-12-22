---
id: NET-009
title: "Repair pairings that only one device remembers"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [networking, pairing, wingdrop, reliability]
last_updated: 2026-12-22
whitepaper: Section 4.5
depends_on: [NET-005]
---

## Outcome

When two devices disagree about being paired, both say so and offer a repair, instead of showing Connected and rejecting the drop.

Prerequisites: [NET-005](NET-005-wingdrop-paired-devices.md).

## Acceptance test

- [ ] Remove the pairing record on one side only. The other side reports the mismatch within one connection attempt, with a repair action, and does not show a healthy state.
- [ ] After the repair, a drop succeeds in both directions, and again after both cores restart.
- [ ] A message from an unknown node cannot create, restore or change a pairing.

## Current state

The receiver resolves the sender with `DeviceRegistry::get_device_by_node`. When there is no match,
`core/src/service/network/protocol/messaging.rs` answers `Rejected { reason: "Unknown device" }`. On 2026-12-22 the server
listed the iPhone as connected while the iPhone answered that way and did not list the server.
With permission, the phone generated a fresh invitation and the server joined it on 2026-12-22.
Both lists then showed the peer and a new offer waited for consent. The 3.17.0 phone still had no prompt.

`network.devices.list` reports `is_connected` from `DeviceRegistry::is_node_connected`, which only checks for an active
transport address. A live transport therefore says nothing about whether the peer still holds the pairing. How the iPhone
lost the record is unknown: a one-sided unpair, a reinstall and a pairing that failed on its last step are all open.

## Technical design

- Return a typed rejection for an unknown peer. Clients must not match on English text.
- Keep the mismatch per peer (`paired_here`, `known_there`) and feed it to the health state of [NET-012](NET-012-give-each-device-one-steady-connection-state-with-a-severity.md).
- Repair is a new pairing with user confirmation on both sides. Reuse the existing pairing session and replace the old
  record under the same device ID.
- Repairing drops any trust grant ([NET-010](NET-010-trust-chosen-devices-to-send-without-a-prompt.md)), because the grant names the previous pairing.

## Implementation steps

- [ ] Collect the paired-device records and pairing logs of the server and the iPhone before changing them, and record the cause or say it was not found
- [ ] Reproduce the one-sided record with two isolated cores in an integration test
- [ ] Add the typed rejection and the per-peer mismatch state, compatible with 3.17.0 peers that send the text only
- [ ] Notify the peer on unpair, and reconcile on the next connection when it was offline
- [ ] Expose the repair action in the desktop, mobile and CLI device views
