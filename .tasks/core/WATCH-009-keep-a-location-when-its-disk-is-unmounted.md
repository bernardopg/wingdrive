---
id: WATCH-009
title: Keep a location when its disk is unmounted
status: To Do
assignee: bernardopg
parent: WATCH-000
priority: High
milestone: M3
sprint: S08
tags: [watcher, indexing, volume, sync, data-loss, bug]
related_tasks: [VOL-001, DESK-099]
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

- [ ] Reproduce it on `main` with a test that fails
- [ ] Keep the unmount information in the watcher event, and treat it as an offline volume
- [ ] Never delete the root of a location from a watcher event. Mark the location as unavailable
- [ ] Publish no deletion for entries of a volume that went away
- [ ] Watch the location again when the volume returns

## Acceptance Criteria

- [ ] After `umount` with the daemon running, the location, its entries, tags, class and policies are still there
- [ ] A paired device keeps the same entries
- [ ] After mounting again, the location updates without a manual rescan
- [ ] Deleting a folder inside the location still removes its entries
- [ ] Checked with a USB disk, by safe eject and by pulling it out
