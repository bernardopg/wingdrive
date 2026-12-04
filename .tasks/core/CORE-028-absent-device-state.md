---
id: CORE-028
title: Sync the data of a device that is not online, and remove a device from a library
status: Done
assignee: bernardopg
priority: Medium
milestone: M4
sprint: S07
tags: [core, sync, devices, multi-device]
related_tasks: [CORE-023, NET-005]
last_updated: 2026-12-04
---

## Description

Found on 2026-12-01 with the laptop, the homelab server and the moto g(7) in the library "Casa".

The library has two devices named "motorola moto g(7)": the everyday app (`2daa18cc…`) and the
debug build installed beside it (`ee4e1645…`), which owns the location `WingDriveTest` (59 entries).
The laptop and the server have that location. The everyday app does not: it has 3156 entries, the
other two have 3215.

Cause: a device asks each peer only for the records that peer owns
(`request_state_batch` in `core/src/service/sync/backfill.rs` sends `device_id: Some(peer)`). Locations,
entries and volumes of a device therefore reach another device only while both are online at the
same time. The two apps on the phone never are, since only the app in the foreground runs its core.
The same happens with any device that leaves for good before a new one joins: the new device sees
the old one in the device list and never gets its files.

A second problem keeps such a device in the library for ever. `network.device.revoke` with
`remove_from_library` deletes only the row in `devices`, and `locations.device_id` is
`ON DELETE RESTRICT`, so the delete fails for a device that owns a location and the action logs a
warning. The removal is also local: it does not reach the other devices.

## Implementation Steps

- [x] Relay: during backfill and catch-up with a peer, also ask it for the records of library
      devices that are not reachable now, with a watermark per owner. No reconciliation on relayed
      data, because the peer's copy can be incomplete.
- [x] Check what the apply path assumes about the sender (acknowledgements go to the owner today).
- [x] Remove a device from a library: delete its locations, entries and volumes, then the device,
      and sync the removal so the other devices drop it too.
- [x] Expose the removal in `wing devices` and in the desktop device menu.

## Acceptance Criteria

- [x] A device that joins a library gets the locations and entries of a device that is offline,
      through a third device that has them.
- [x] Removing a device with locations from a library succeeds and reaches the other devices.
- [x] A sync integration test covers both cases.

## Done (2026-12-04)

- Relay: `BackfillManager::relay_absent_devices` (`core/src/service/sync/backfill.rs`) runs after
  the peer's own records in the initial backfill and in every catch-up. For each library device
  that is neither this one, the peer, nor connected (`get_connected_sync_partners`), it asks the
  peer for that owner's device-owned records, model by model in dependency order, with
  `backfill_peer_state(peer, owner, ...)` and `request_state_batch(peer, owner, ...)`. The
  watermark is per (peer, owner, model), key `relay:<owner>:<model>`, apart from the owner's own;
  `reconcile` is always off for relayed data.
- Apply path: the responder already filtered `StateRequest` by any `device_id` and answers with
  `device_id` set to that owner; the receiver applies records under the response's `device_id`
  (`source_device_id`), so relayed records keep their owner. Backfill sends no acknowledgements;
  the acknowledgements that go to the owner belong to real-time `StateChange`, which relay does not
  use.
- Removal: `Library::remove_device` (`core/src/library/device_removal.rs`) deletes the entry tree
  of each location the device owns, the locations, its volumes and the device row in one write
  transaction, then syncs the deletion of the `device` row (a shared model).
  `device::Model::apply_shared_change` runs the same removal on every other device, except on the
  removed device itself, which keeps its data. `network.device.revoke` with `remove_from_library`
  uses it and now fails loudly instead of logging a warning, and refuses the current device.
- Exposed in `wing devices remove <id> [-y]` and in the desktop device menu, whose "Remove from
  library" already sent `remove_from_library: true` and failed for a device with locations.
- Docs: "Device-owned data of offline devices" and "Removing a device from a library" in
  `docs/core/library-sync.mdx`, replacing the warning that pointed here.
- Tests: `core/tests/sync_absent_device_test.rs` (in `scripts/ci-rust.sh`, two-device sync step):
  Alice holds the location, volume and entries (13) of Ghost, a device that is never connected; Bob
  catches up with Alice and gets all of them under Ghost, a second catch-up changes nothing, then
  `remove_device(Ghost)` on Alice removes them there and the removal reaches Bob, who drops Ghost,
  its location, volume and entries while Alice and Bob stay. With the relay reverted, the test
  fails with "Ghost's records reaching Bob did not happen within 60s". Unit tests for the absent
  device filter and the relay watermark key, and the CLI payload of `wing devices remove`.

Not done here: a real-device check with the moto g(7) library "Casa" (the everyday app should get
the `WingDriveTest` location through the laptop or the server, and removing the debug app device
should succeed on every device). It needs a release with this change on those devices.

