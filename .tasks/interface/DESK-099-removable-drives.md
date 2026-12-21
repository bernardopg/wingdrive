---
id: DESK-099
title: "Validate hotplug and safe eject on desktop"
status: In Progress
assignee: bernardopg
parent: DESK-000
priority: High
milestone: M3
sprint: S11
tags: [desktop, linux, volumes, udisks, sidebar, partial]
last_updated: 2026-12-21
whitepaper: Section 6.4
depends_on: [DESK-104]
---

## Outcome

Recheck the existing volume UI and mount policy with removable and fixed drives. Treat prior simulated results separately from hotplug proof.

Prerequisites: [DESK-104](../interface/DESK-104-distinguish-fixed-linux-mounts-from-removable.md).

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Capture plug, mount, busy eject, safe eject and reconnect on Linux. Verify a single row, stable identity and no mount of a fixed system partition.

## Engineering notes and existing criteria

## Description

USB drives, SD cards and external disks did not behave as in other file managers (reported by the
author on 2026-12-05). Three causes:

- UDisks2 (udiskie, GNOME, KDE) mounts them under `/run/media/<user>/<label>`. The Linux detection
  hid every mount under `/run/` as a system mount and classified it `MountType::System`, so the
  drive never showed under Volumes and Eject refused it.
- The directory watcher saw only `/media` and `/mnt`; a drive appeared at the next 30 second
  refresh at best. Partitions nothing mounted (a second disk, a Windows partition) never showed.
- Eject ran `umount`, which needs root for a drive the session mounted, and never powered the
  drive off.

## Implementation Steps

- [x] `/run/media/` and `/media/` mounts are external and visible (`utils::is_removable_media_mount`)
- [x] `volume::drives`: `lsblk -J -b` parsing, mountable filter (no EFI, Microsoft reserved, Windows recovery, swap, LUKS, LVM, RAID, loop), `udisksctl` mount, unmount and power-off
- [x] Linux poll every 2 s of `/proc/self/mounts` and `/sys/class/block`; on a change refresh the volumes, the drive list (`Event::DrivesChanged`) and mount removable drives plugged in since the last scan
- [x] `services.auto_mount_removable` (default on): config, `config.app.get/update`, `wing settings set --auto-mount`, Settings > Services switch
- [x] `volumes.drives` core query and `volumes.mount` core action
- [x] Eject through UDisks2 with power-off of a removable disk when nothing else on it is mounted, then an immediate refresh
- [x] Sidebar: unmounted drives under Volumes (click mounts and opens), eject button next to mounted external volumes, toasts on success and failure
- [x] Docs (`docs/core/volumes.mdx`) and changelog

## Acceptance Criteria

- [x] A USB drive plugged in shows under Volumes within a few seconds, mounted, with automatic mounting on; with it off it shows dimmed below the volumes and a click mounts and opens it
- [x] The eject button unmounts the drive without a password and powers it off; the volume leaves the sidebar
- [x] A drive mounted by another automounter (udiskie) shows under Volumes as external and ejects the same way
- [x] Partitions that are not mounted (the Windows partition on the author's laptop) are listed by label or size, and EFI, reserved and recovery partitions are not
- [x] Unit tests cover the `lsblk` parsing, the mountable filter, the power-off decision, the `udisksctl` output and the classification of `/run/media`; interface tests cover the list, mounting, the drive event and eject results

## Implementation Notes

macOS and Windows mount drives themselves; `volumes.drives` reports none there. Windows eject is
still not implemented (it says to use Explorer).

## Evidence

- 2026-12-05, dev daemon in an isolated instance on the author's laptop: `wing volume drives`
  lists `/dev/nvme0n1p2  -  ntfs  511.1 GB` only; the Microsoft reserved (`nvme0n1p1`) and Windows
  recovery (`nvme0n1p3`) partitions, the empty SD reader (`sdb`) and the mounted disks are left
  out. `wing volume mount /dev/sda1` (mounted) answers "is not a drive that can be mounted",
  `/dev/../etc/passwd` "is not a device path". `wing settings set --auto-mount false` turns the
  setting off and it is stored in `wingdrive.json`.
- `udisksctl loop-setup` needs an administrator password, so no USB drive could be simulated; the
  plug, eject and power-off criteria wait for a real drive on the author's machine. That run also
  showed `udisksctl` writes "Error creating textual authentication agent" before the real error
  when it has no terminal; errors now keep the last line.
- Tests: `cargo test -p wing-core --lib volume::` (102, including 7 in `volume::drives`),
  `cargo test -p wing-cli volume` (27), `bun test` of `DrivesSection.test.tsx` (7),
  `settingsPages.test.tsx` (10), `NetworkSection.test.tsx` and `catalogParity.test.ts`; workspace
  clippy, interface typecheck.

## Linux USB replay, 2026-12-21

Used disposable daemon profiles and a real Seagate BUP Slim USB HDD with an
EFI partition and one NTFS data volume. The kernel refused the first mount
because the dirty flag was set. A read-only NTFS check passed, followed by
`ntfsfix -d` on the test partition. No force mount or format was used.

- `wing volume drives` listed one removable data partition. The EFI partition
  stayed unmounted. `wing volume mount` and `wing volume list --all` returned
  one visible external HDD and removed the unmounted row.
- Holding a 1 MiB test file open made `wing volume eject` return target busy.
  Its SHA-256 still matched. Removed the fixture, unmounted with UDisks and
  mounted through udiskie. The same fingerprint remained.
- `wing volume eject` unmounted and powered off without a password. The USB
  device disappeared. Cycling only its host port brought it back with one
  mounted volume and the same fingerprint. The privileged port cycle was
  test setup. The application ran unprivileged.
- To attribute the mount to WingDrive alone, a private lsblk wrapper hid the
  disk and its partitions until an unmount, then exposed the real devices.
  With auto-mount disabled there was no request for ten seconds. With it
  enabled, the daemon issued one UDisks mount in about one second. Manual
  mount and restart preserved the fingerprint and setting.
- The seven DrivesSection tests cover the sidebar click, navigation and
  failures separately. No production library or preference was changed.
