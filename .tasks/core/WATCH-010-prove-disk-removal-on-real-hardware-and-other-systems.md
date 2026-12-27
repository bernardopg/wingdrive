---
id: WATCH-010
title: "Prove disk removal on real hardware and other systems"
status: To Do
assignee: bernardopg
parent: WATCH-000
priority: Medium
milestone: M3
sprint: S11
tags: [watcher, indexing, volume, validation]
related_tasks: [VOL-010, WATCH-009, DESK-099]
last_updated: 2026-12-27
---

## Description

WATCH-009 keeps a location while its disk is away. It was proved with loop devices, a truncated image and a FUSE share on Linux. These cases are open:

- A USB disk with vfat or exFAT, by safe eject and by pulling it out
- NFS and SMB shares
- macOS and Windows, which have no mount table to read: an empty mount point would still be scanned there
- Two fixed disks that take turns at one mount point look the same
- A location whose files moved to a disk with another identity or mount point has to be added again
- `mark_tracked_volume_offline` changes the local row only, so paired devices see an unplugged disk as online
- A folder that was only browsed is not watched again after its disk returns
- An overflow of the inotify queue is ignored until the next periodic check (`crates/fs-watcher/src/event.rs`)

## Implementation Steps

- [x] Run the two USB checks and the NFS and SMB checks, and record them
- [ ] Protect an empty mount point on macOS and Windows
- [ ] Let the user accept a new disk or mount point for an existing location
- [ ] Publish the offline and the online state of a disk to paired devices
- [ ] Rescan after an overflow of the watcher queue

## Acceptance Criteria

- [x] Ejecting a USB disk and pulling it out both keep the location, and it catches up when the disk returns
- [ ] The same holds for a share that drops and for macOS and Windows
- [ ] A paired device shows an unplugged disk as offline
- [ ] Changes lost by an overflow show up without a restart

## Device Checks (2026-12-27, release 3.19.0)

- **USB, Linux:** three partitions (vfat and exFAT) ejected and two USB disks pulled out. The locations, the index and six tags stayed. The app noticed in 1 to 2 seconds. Files added, changed, renamed and deleted while the disk was away showed up in less than 2 seconds after it returned.
- **NFS 4 and SMB, Linux:** the server was stopped for at least 35 seconds. Commands kept answering in 40 to 260 ms, the location was marked unavailable after 25 to 50 seconds, and it caught up in less than 7 seconds. Nothing was lost.
- **Windows 11:** a virtual disk was detached and attached, with a drive letter and mounted on a folder. The locations stayed, and a rescan of the empty mount point kept the index. The scan state stays `Failed` after that.
- **Paired device:** it shows every volume of the other computer as offline, also while the disk is connected. `is_online` is never sent and starts as false, so the redundancy page says "Second copy offline" for all files.
- **Overflow confirmed:** with a queue of 16,384 events, 18,081 files were on the disk and 13,176 in the index. Deleted files were still listed and nothing was logged. `wing location rescan` corrects it.
- **macOS 26 (virtual machine):** disk images with APFS, HFS+ and exFAT were detached and attached, by `hdiutil` and by `wing volume eject`. The locations, the index and changes made after the return were right. The online state follows after 15 to 30 seconds. An empty folder at the mount point kept the index when the location knew its disk, also after a rescan and a restart. When the location was added right after the disk was connected, the index was deleted: [VOL-010](VOL-010-keep-a-location-and-its-disk-together.md).
- **Phone:** it also shows every volume of other devices as offline.
- **Not tested:** a network share on macOS (the system asks for permission in a window) and pulling a real USB disk out of a Mac or a Windows computer.
