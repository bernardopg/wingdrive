---
id: VOL-010
title: "Keep a location and its disk together when a path changes"
status: In Progress
assignee: bernardopg
parent: VOL-000
priority: High
milestone: M3
sprint: S11
tags: [volume, location, macos, ios, bug]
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

- [ ] Write the mount point when it changes, and publish it to paired devices
- [ ] Before a location is added, detect volumes again when the folder is on a device that no known volume has, and correct locations that already have the wrong volume
- [ ] Identify an external APFS volume by its volume UUID, with a migration for the volumes that are already tracked
- [ ] Check what else stores a path of the iOS container: locations, sidecars, thumbnails
- [ ] Follow a disk of a location to its new mount point, or ask the user

## Acceptance Criteria

- [ ] After an update of the iOS app, Browse shows the files of the phone, and a location added before the update still works
- [ ] A location added right after a disk was connected belongs to that disk on macOS, Linux and Windows
- [ ] On macOS an empty folder at the mount point deletes nothing, also for a disk that WingDrive has never seen before
- [ ] A disk that returns under another name or folder keeps its volume, its locations and its tags
