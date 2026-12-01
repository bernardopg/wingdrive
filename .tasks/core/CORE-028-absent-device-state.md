---
id: CORE-028
title: Sync the data of a device that is not online, and remove a device from a library
status: To Do
assignee: bernardopg
priority: Medium
milestone: M4
sprint: S07
tags: [core, sync, devices, multi-device]
related_tasks: [CORE-023, NET-005]
last_updated: 2026-12-01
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

- [ ] Relay: during backfill and catch-up with a peer, also ask it for the records of library
      devices that are not reachable now, with a watermark per owner. No reconciliation on relayed
      data, because the peer's copy can be incomplete.
- [ ] Check what the apply path assumes about the sender (acknowledgements go to the owner today).
- [ ] Remove a device from a library: delete its locations, entries and volumes, then the device,
      and sync the removal so the other devices drop it too.
- [ ] Expose the removal in `wing devices` and in the desktop device menu.

## Acceptance Criteria

- [ ] A device that joins a library gets the locations and entries of a device that is offline,
      through a third device that has them.
- [ ] Removing a device with locations from a library succeeds and reaches the other devices.
- [ ] A sync integration test covers both cases.
