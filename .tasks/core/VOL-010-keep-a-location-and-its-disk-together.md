---
id: VOL-010
title: "Keep a location and its disk together when a path changes"
status: To Do
assignee: bernardopg
parent: VOL-000
priority: High
milestone: M3
sprint: S11
tags: [volume, location, macos, ios, bug, partial]
related_tasks: [VOL-007, VOL-008, WATCH-010]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0. The stored path of a disk and the disk of a location are written once and never corrected.

- **iOS: the storage of the phone looks empty after an update of the app.** iOS gives the app a new container path. `volumes.mount_point` keeps the old one, because `update_tracked_volume_state` (`core/src/volume/manager.rs`) does not write it. The app opens that path and says "No items". With the path corrected by hand, the same screen listed the files. Seen in the simulator after installing the app again. A real iPhone did not show it on 2026-12-27: a library from November still listed the files after several updates installed over the app.
- **Linux: the same row stays wrong** after a USB partition is mounted at another folder. The computer itself shows the new path, because it asks the detection. Paired devices only have the row.
- **macOS: a location on a disk that was connected a moment ago belongs to the boot disk.** Detection takes up to 30 seconds. Until then `/` is the longest match for the path, and the location keeps that volume for good. It never goes offline with its disk, and the redundancy page counts it on the wrong disk.
- **macOS: that location loses its index** when the disk leaves and an empty folder stays at the mount point. All 40 files left the index within 9 seconds, without a rescan, and were not back 40 seconds after the disk returned. With the right volume the index stayed, also after a rescan of the empty folder.
- **macOS: an APFS disk that returns as `/Volumes/NAME 1` is a new disk.** Its fingerprint comes from the mount point, so the tracked volume stays offline and the location is not found.

## Implementation Steps

- [x] Write the mount point when it changes, and publish it to paired devices
- [x] Before a location is added, detect volumes again when the folder is on a device that no known volume has, and correct locations that already have the wrong volume
- [x] Identify an external APFS volume by its volume UUID, with a migration for the volumes that are already tracked
- [x] Check what else stores a path of the iOS container: locations, sidecars, thumbnails
- [x] Follow a disk of a location to its new mount point, or ask the user

## Acceptance Criteria

- [x] After an update of the iOS app, Browse shows the files of the phone, and a location added before the update still works
- [ ] A location added right after a disk was connected belongs to that disk on macOS, Linux and Windows
- [ ] On macOS an empty folder at the mount point deletes nothing, also for a disk that WingDrive has never seen before
- [ ] A disk that returns under another name or folder keeps its volume, its locations and its tags

## Evidence

2026-12-27 on Linux, with a virtual ext4 disk that `udisks` mounted, because no USB disk was connected:

- A folder added 0.3 seconds after the mount belongs to the volume of the disk.
- With the disk gone and an empty folder in its place, a rescan refuses with "its disk is not mounted" and keeps the index.
- The disk came back at `/run/media/<user>/WDTESTE1`. The location followed within 3 seconds, with the same volume and the same entries, so tags stay.
- At a folder below `/mnt` this happens only for a removable device. An internal disk there counts as a system mount.

2026-12-27, iPhone XS with iOS 18.7.12: a reinstall gave the app another container folder. Two locations followed it, their files open, and the paired Thinkpad has the new paths as well.

A location inside another one follows the disk as well, which a unit test covers (#847).

macOS and Windows were not checked with this change. On 2026-12-27 the owner decided to release 3.20.0 without a check on macOS. The three open criteria need a macOS and a Windows computer with a removable disk, so do them together with [WATCH-010](WATCH-010-prove-disk-removal-on-real-hardware-and-other-systems.md).
