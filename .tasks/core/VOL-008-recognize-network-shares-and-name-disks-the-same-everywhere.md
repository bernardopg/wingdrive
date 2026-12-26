---
id: VOL-008
title: "Recognize network shares and name disks the same everywhere"
status: To Do
assignee: bernardopg
parent: VOL-000
priority: Medium
milestone: M6
sprint: S10
tags: [volume, network, classification, mobile, bug]
related_tasks: [VOL-001, VOL-002, VOL-007]
last_updated: 2026-12-26
---

## Description

Found by VOL-002 and not changed there:

- On Linux an NFS or SMB share mounted under `/mnt` or `/media` counts as an external disk, because the path is checked before the filesystem (`core/src/volume/classification.rs`). Detection then writes a `.wingdrive-volume-id` file on the server. The network rule also knows only `nfs` and `cifs`, not `nfs4` or `fuse.sshfs`.
- The boot disk of a device has a rule of its own (`detect_boot_disk_type` in `core/src/domain/device.rs`). It says `HDD` for a virtual disk on Linux, and on macOS when `diskutil` does not know.
- Every APFS volume has an unknown disk type, because `core/src/volume/fs/apfs.rs` never asks `diskutil`.
- A name given with `wing volume track --name` is stored and not shown (`core/src/ops/volumes/list/query.rs`).
- `VolumeDetectionConfig::run_speed_test` is never read.
- The phone shows the type of a disk, without the signals or the choice.
- The rules of VOL-002 were tested with a fake sysfs, disk images and the virtual disk of a cloud machine. No USB enclosure, hard disk or file server was connected.

## Implementation Steps

- [ ] Check the filesystem before the path, with `is_network_filesystem` of `core/src/volume/utils.rs`, and write no file on a server
- [ ] Use the signals of VOL-002 for the boot disk and for APFS volumes
- [ ] Show the stored name, and send a change of it to the clients
- [ ] Remove the unused setting
- [ ] Show the signals and the choice on the phone
- [ ] Run the detection and the measurement with a hard disk, a USB stick, a USB enclosure and a share, and correct the limits of the measurement if they are wrong
- [ ] Retake the overview image with `just doc-images overview` on a computer with a real disk

## Acceptance Criteria

- [ ] An NFS and an SMB share under `/mnt` are network volumes, and nothing new appears on the server
- [ ] The boot disk and its volume never name two different types
- [ ] The internal volume of a Mac has a type and the signals behind it
- [ ] The name given with `--name` shows in the list and in the overview, also after a restart
- [ ] A table names each real disk that was connected, its signals, its measured times and its type
