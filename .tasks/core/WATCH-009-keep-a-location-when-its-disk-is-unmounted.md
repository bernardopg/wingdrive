---
id: WATCH-009
title: Keep a location when its disk is unmounted
status: Done
assignee: bernardopg
parent: WATCH-000
priority: High
milestone: M3
sprint: S08
tags: [watcher, indexing, volume, sync, data-loss, bug]
related_tasks: [VOL-001, DESK-099, WATCH-010, INDEX-015]
last_updated: 2026-12-26
---

## Description

On Linux, unmounting a disk while the daemon watches a location on it deletes the location, with its index, class and job policies. The files on the disk are not touched. Reproduced during VOL-001 at b46643c7c with a mounted loop image: `umount` made the row disappear from `locations`. Not yet reproduced on a build of `main` or with real USB hardware.

The path comes from reading the code:

1. The kernel sends `IN_UNMOUNT` for the watched root. `notify` 9.0.0 reports it as a `Remove` with the info `unmount`.
2. `crates/fs-watcher/src/event.rs` maps every `Remove` to `RawEventKind::Remove` and drops that info.
3. `handle_remove` in `core/src/ops/indexing/change_detection/handler.rs` deletes the entry. It does not check whether the path is the root of a location or whether the volume is gone.
4. `core/src/ops/indexing/change_detection/persistent.rs` publishes the deletions to the paired devices and deletes the entries.
5. `locations.entry_id` has `ON DELETE CASCADE`, so the location goes too.

## Implementation Steps

- [x] Reproduce it on `main` with a test that fails
- [x] Keep the unmount information in the watcher event, and treat it as an offline volume
- [x] Never delete the root of a location from a watcher event. Mark the location as unavailable
- [x] Publish no deletion for entries of a volume that went away
- [x] Watch the location again when the volume returns

## Acceptance Criteria

- [x] After `umount` with the daemon running, the location, its entries, tags, class and policies are still there
- [x] A paired device keeps the same entries
- [x] After mounting again, the location updates without a manual rescan
- [x] Deleting a folder inside the location still removes its entries

## Evidence (2026-12-26)

Merged in #819 at eb697520d. Checked at 366f013b8 on Linux (Ubuntu 24.04, kernel 6.18) with ext4 images on loop devices and debug builds.

The check with a real USB disk was not done, because the machine has none. It moved to [WATCH-010](WATCH-010-prove-disk-removal-on-real-hardware-and-other-systems.md), with NFS, SMB, macOS and Windows.

| Item | Proof |
|---|---|
| Reproduced on `main` | `cargo test -p wing-core --test location_unmount_test` on d3badb034: all 8 cases fail. Live, 8 s after `umount` the library had no location, no entries and 5 tombstones |
| The location, its entries, tags, class and policies stay after `umount` | `an_unmounted_disk_keeps_its_location_and_the_location_catches_up_when_it_returns`, and a live check with `wing-daemon`: no tombstones |
| A lazy unmount, a daemon that starts without the disk, a disk that fails to read, another disk at the mount point, a disk inside a location | One case each in the same suite |
| A paired device keeps the same entries | `a_paired_device_keeps_the_entries_of_an_unmounted_disk` (two cores in one process) |
| The location updates by itself after mounting | The same suite. Live it took 1.6 s for a disk and 5 to 24 s for a FUSE share |
| Deleting a folder inside the location still removes its entries | The same suite, after the disk returned |

`core/src/ops/indexing/presence.rs` decides whether a disk is there. It asks the kernel for the mount table and compares it with the disks the index was read from, which are saved per location. A rescan of a location whose disk is away now fails. A scan deletes an entry only when its path is missing or a rule hides it.

Limits: macOS and Windows have no mount table to read, so an empty mount point would still be scanned there. Two fixed disks that take turns at one mount point look the same. Other defects that the session found are in WATCH-010 and [INDEX-015](INDEX-015-fix-the-scan-defects-found-with-nested-locations.md).
