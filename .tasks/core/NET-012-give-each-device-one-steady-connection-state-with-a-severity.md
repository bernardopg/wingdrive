---
id: NET-012
title: "Give each device one steady connection state with a severity"
status: Done
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [networking, devices, health, ux]
last_updated: 2026-12-24
whitepaper: Section 4.5
depends_on: [NET-001]
---

## Outcome

Every client shows the same state for a device, and the state changes only when something changed.

Prerequisites: [NET-001](NET-001-iroh-p2p-stack.md).

## Acceptance test

- [x] Hold two devices connected and idle for 30 minutes. The reported state does not change, and the log explains any reconnect.
- [x] Fixtures for each severity produce the same state and reason in `network.devices.list`, the CLI, the desktop and the phone.
- [x] Closing one of two connections to a peer does not mark it offline. Losing the last one does, within a documented bound.

## Current state

The core decides the state of a device once (`core/src/service/network/device/health.rs`): a severity and every reason that applies,
the most severe first. `network.devices.list` returns it with the route and the latency, and `PairedDevicesChanged` announces a
change. The CLI, the desktop, the web and the phones only translate it.

A device is connected while any of its connections is alive (`core/src/service/network/core/liveness.rs`). When the last one ends,
the state holds for 10 seconds while the core dials again. A peer that vanishes is offline after 40 seconds at most, and one that
quits is offline at once. Every change is logged as `Device state changed` with its source and reason.

### The hypothesis about flapping

Not confirmed. Two idle paired daemons on this machine were sampled once a second for 30 minutes before the logic changed:
3358 samples, always connected. The old code did read one tracked connection per node, so it could report a device as offline
while another connection was alive. The new code cannot, and a test covers it. The 60 second ping that was meant to check the
connection was never started, and is removed.

The same measurement with the final build: 3174 answers in 29 minutes, all `ok` and connected. No connection ended, so the log has
no reconnect to explain. An earlier run of the same code gave 3192 answers with the same result.

### Found on the way

- The goodbye message of a daemon that quits had no length in front of it, so no version ever read it. Quitting also waited half
  a second whether or not it had arrived. Now it waits until each device has read it, for one second at most.
- A device that reconnects within the 10 seconds is asked again whether it still has the pairing
  ([NET-009](NET-009-repair-pairings-that-only-one-device-remembers.md)). Without that, a lost pairing looked healthy.
- Unpairing closed only the newest connection of each protocol. The ones it had replaced stayed open. Now all of them close.

### Evidence for the acceptance test

- Same state and reason everywhere: the 16 cases of `packages/ts-client/src/__fixtures__/deviceHealth.json` are checked by the core,
  the CLI (`apps/cli/src/domains/network/health.rs`), the interface (`DeviceStatus.test.tsx`) and the phone (`peerStatus.test.ts`).
- One of two connections, the last one, a peer that vanishes and one that quits:
  `a_device_is_offline_only_without_any_connection` with two cores.
- In the web app with two isolated daemons, in English and Portuguese: "Cannot save files" 0.2 seconds after the destination became
  read-only, healthy again 0.2 seconds after that ended, offline 0.2 seconds after the other daemon quit, and back within 15 seconds
  of its restart. `wing network devices` said the same each time.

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

- [x] Log state transitions with the source and reason, and measure an idle pair before changing the logic
- [x] Aggregate all live connections of a node instead of sampling one
- [x] Add hysteresis for the transition to offline and document the bound
- [x] Add severity, reasons, path kind (direct or relay) and latency to the device output
- [x] Emit an event on change so clients can stop fast polling
- [x] Unit test the severity table, including combinations
