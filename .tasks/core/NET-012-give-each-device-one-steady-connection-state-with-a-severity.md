---
id: NET-012
title: "Give each device one steady connection state with a severity"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [networking, devices, health, ux]
last_updated: 2026-12-22
whitepaper: Section 4.5
depends_on: [NET-001]
---

## Outcome

Every client shows the same state for a device, and the state changes only when something changed.

Prerequisites: [NET-001](NET-001-iroh-p2p-stack.md).

## Acceptance test

- [ ] Hold two devices connected and idle for 30 minutes. The reported state does not change, and the log explains any reconnect.
- [ ] Fixtures for each severity produce the same state and reason in `network.devices.list`, the CLI, the desktop and the phone.
- [ ] Closing one of two connections to a peer does not mark it offline. Losing the last one does, within a documented bound.

## Current state

Three sources describe a connection today: the cached `DeviceState`, `is_node_connected` through Iroh's active addresses,
and the RTT that `core/src/service/network/core/event_loop.rs` reads from one tracked connection per node. Reading the
code suggests that a missing RTT on that one connection can move a device from Connected to Paired and back. This is a
hypothesis: no flapping was captured in the core. [MOB-024](../mobile/MOB-024-stop-the-network-tab-from-flickering-on-every-refresh.md) covers a separate cause in the mobile screen.

## Technical design

| Severity | Colour | Meaning | Examples |
|---|---|---|---|
| Error | Red | The user must act, or files will not arrive | Pairing known on one side only, identity mismatch, destination not writable |
| Warning | Yellow | It works with a relevant limit | Relay path only, incompatible version, low space at the destination, last drop failed |
| Offline | Grey | Not reachable now, nothing wrong recorded | Phone suspended, computer off |
| OK | Green | Reachable and paired on both sides | |

The core computes severity and typed reasons once, and clients translate them. Error wins over Offline, so a broken
pairing stays visible while the device is away. Shape and text accompany the colour.

## Implementation steps

- [ ] Log state transitions with the source and reason, and measure an idle pair before changing the logic
- [ ] Aggregate all live connections of a node instead of sampling one
- [ ] Add hysteresis for the transition to offline and document the bound
- [ ] Add severity, reasons, path kind (direct or relay) and latency to the device output
- [ ] Emit an event on change so clients can stop fast polling
- [ ] Unit test the severity table, including combinations
