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
related_tasks: [WATCH-009, DESK-099]
last_updated: 2026-12-26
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

- [ ] Run the two USB checks and the NFS and SMB checks, and record them
- [ ] Protect an empty mount point on macOS and Windows
- [ ] Let the user accept a new disk or mount point for an existing location
- [ ] Publish the offline state of a disk to paired devices
- [ ] Rescan after an overflow of the watcher queue

## Acceptance Criteria

- [ ] Ejecting a USB disk and pulling it out both keep the location, and it catches up when the disk returns
- [ ] The same holds for a share that drops and for macOS and Windows
- [ ] A paired device shows an unplugged disk as offline
- [ ] Changes lost by an overflow show up without a restart
