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
last_updated: 2026-12-27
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

## Device Checks (2026-12-27, release 3.19.0)

- **Shares confirmed:** an SMB share under `/mnt` is an external volume, and `.wingdrive-volume-id` appears on the server. An NFS 4 share is a secondary system volume.
- **The measurement cannot recognize a USB hard disk.** The enclosure reports no rotation, and the test reads back what it has just written, which comes from the cache of the disk. The type stays `Unknown`. The time of a flushed write is what tells the disks apart.
- **`UDISKS_IGNORE=1` is not respected:** the app mounts a removable disk that the system rules hide from desktops.

| Disk | Signal | Read / write | Read / write latency | Type |
|---|---|---|---|---|
| NVMe, internal (two) | bus, no rotation | 1915 / 1179 MB/s | 74 / 750 µs | SSD, High |
| SATA SSD (homelab) | no rotation | not measured | not measured | SSD, High |
| SATA hard disks, btrfs on two (homelab) | rotation 5400 rpm | not measured | 4.8 to 12.7 / 49 to 60 ms | HDD, Low |
| Seagate BUP Slim, USB hard disk | none | 35 / 27 to 31 MB/s | 0.46 to 0.73 / 9.6 ms | Unknown |
| Phone as a USB disk (eMMC) | none | 31 to 33 / 9 to 23 MB/s | 0.32 / 1.0 to 1.2 ms | SSD, Low |
| NFS 4 share | network | 106 / 65 MB/s | not recorded | Unknown |
| SMB share | network | 104 / 33 MB/s | not recorded | Unknown |

- **macOS 26 (virtual machine):** `diskutil info` answers `Solid State: Yes` for the internal APFS volume, and the app says `Unknown` with "the system reports nothing about the disk". An APFS disk image does not even show that it is a disk image. HFS+ and exFAT images do.
- **iPhone simulator:** the storage is an SSD with high confidence, from the built-in flash. The Moto G7 reports its internal storage correctly too.
- **A share of another device is taken for a cloud volume on the phone.** The Moto G7 logs `Failed to load credentials for cloud volume smb` for the SMB share of the laptop.
