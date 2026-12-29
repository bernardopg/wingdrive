---
id: VOL-012
title: "Accept a replaced disk and identify fixed disks on Windows"
status: To Do
assignee: bernardopg
parent: VOL-000
priority: High
milestone: M3
sprint: S11
tags: [volume, location, windows, linux, macos, bug]
related_tasks: [VOL-007, VOL-008, VOL-010, WATCH-010]
last_updated: 2026-12-29
---

## Description

Found in the review of #871. That change names an internal disk on Linux by the UUID of its filesystem, so another disk at the same mount point no longer takes over the index of the first one. These points stay open:

- **A disk that was replaced on purpose.** A person copies `/home` to a larger disk and mounts it at the same place. The locations below it are refused, because another disk is mounted there. The only way out is to add each location again, which loses its tags, collections and settings. WingDrive must not guess here, so it has to ask.
- **Windows still names a fixed disk by its drive letter** (`core/src/volume/platform/windows.rs`, `detect_volumes`). That includes a USB hard disk, which counts as a fixed drive. Another disk with the same letter takes over the volume of the first one and its index. `core/src/volume/mounts.rs` has no mount table for Windows, so nothing stops a rescan either.
- **HFS+ and exFAT volumes on macOS** that take no identity file are still named by their mount point (`core/src/volume/platform/macos.rs`).
- **The capacity of the boot disk is missing on Linux.** `detect_boot_disk_capacity` (`core/src/domain/device.rs`) looks for a partition in `/sys/block`, which only lists whole disks.
- **Windows does not say how a disk is connected** in its class evidence (`class_signals` in `windows.rs`), although `windows_disk.rs` reads the bus now.
- **`UDISKS_AUTO=0` is not respected** (`core/src/volume/drives.rs`). The rule asks for no automatic mount, and the disk stays visible.

## Implementation Steps

- [ ] Add an action that gives the locations of a missing volume to the volume that is mounted in its place, with a preview of what matches
- [ ] Offer it where a location says that another disk is mounted, on the desktop, the web and the CLI
- [ ] Name a fixed volume on Windows by its volume GUID or serial number, and move the rows that are tracked already
- [ ] Read a mount table on Windows, so that a rescan refuses when another disk has the drive letter
- [ ] Name HFS+ and exFAT volumes on macOS by the volume UUID
- [ ] Read the capacity of the whole disk below the root partition, also with LVM, LUKS and btrfs
- [ ] Add the bus to the class signals on Windows
- [ ] Do not mount a disk with `UDISKS_AUTO=0` by itself

## Acceptance Criteria

- [ ] After a person confirms a replaced disk, its locations open, and tags, collections and settings are still on the files that exist on the new disk
- [ ] Nothing changes without that confirmation, and a file that the new disk does not have is shown as missing before the confirmation
- [ ] On Windows two disks that get the same drive letter one after the other keep two volumes, and a rescan of the wrong one deletes nothing
- [ ] A library from an earlier version keeps its volumes, locations and tags on Windows and macOS
- [ ] The device page shows the capacity of the boot disk on Linux
