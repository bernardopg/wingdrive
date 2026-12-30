# Task audit

[Roadmap](ROADMAP.md) · [Planning rules](PLANNING.md) · [Script](audit.py)

The original review compares the task files with `main` at `dc579357f` (3.17.0), with CI and with the published release. It precedes the
work of M10. It is a review of records. No feature was run for it, and no task was closed.

## December integration, 2026-12-30

The comparison starts at [3.20.0](https://github.com/bernardopg/wingdrive/releases/tag/v3.20.0).
At `8ce902d1d`, 27 pull requests had reached main. The board in
[the integration pull request](https://github.com/bernardopg/wingdrive/pull/889)
records 377 tasks done, one in progress (MOB-022) and 147 to do. The 20 tasks
below account for the change from 357 done. Their code was already on main.
The [changelog](../CHANGELOG.md#unreleased) lists upgrade instructions and
user-visible changes. They remain unreleased until the next version ships.

### Completed since 3.20.0

| Tasks | Outcome | Pull requests |
|---|---|---|
| DESK-110, DESK-111, DESK-113, DESK-114 | Media view keeps the right folder, order, scroll position, styles and dates. | #849, #852 |
| CLI-013, CLI-014, CORE-034 | Pipes close quietly. Named instances use separate ports and data folders. | #854, #858 |
| CORE-035 | Daemons respect open libraries and clean up interrupted creation and deletion. | #855 |
| FILE-011, FILE-012, FILE-013 | Folder transfers count children, handle a file in place of a folder and keep names that differ only in case. | #856 |
| FILE-016, FILE-017, FILE-019 | Cloud copies preserve colliding names and old versions. A move can cross disks and a pull can stop. | #870, #879 |
| INDEX-015, SEARCH-006 | Rescans handle empty folders and missing disks. Filters apply outside the index. | #853 |
| SEC-012 | Network readers bound message sizes before allocating memory. | #850 |
| RED-001 | A second copy counts after verification and indexing on an independent volume. | #860 |
| ADAPT-031, ADAPT-035 | Source relationships and counts match the list as records arrive. | #861, #874 |

### What the 14 branches add in #889

These changes have separate acceptance checks. The completion count above excludes them.

| Area | Change under validation | Pull requests |
|---|---|---|
| SEC-014 | The daemon enforces library permissions. Desktop, web and mobile ask the owner to choose access after pairing or upgrading. | #857, #878, #881 |
| JOB-004, JOB-005 and client events | Pause, cancellation, progress and recovery after missed updates work together. Review remaining retention and logging criteria separately. | #859, #885, #886 |
| FILE-018 and cloud transfers | Keep partial copies private and outside the index. Protect a cloud item when it is its own destination. | #883, #884 |
| VOL-007, VOL-008, VOL-012 and CORE-038 | Identify disks and shares, limit free-space updates and preview a disk replacement before accepting it. | #871, #880, #888 |
| CORE-039, LSYNC-030, INDEX-017 | Disambiguate device names, transfer a full library and check content again after an edit. | #873, #882, #887 |
| VSS-007, VSS-008 | Respect derivative options and test the encoder before using hardware acceleration. | #859, #886 |

### What remains open

- **Transfers and access.** Finish the Android directions of NET-017 on one release with MOB-022 and NET-008. Test the access upgrade on devices. SEC-016 covers recovery after the loss of all managers. LSYNC-026 needs its first fix in a published release before public sharing.
- **Library safety.** CORE-037 needs a tagged file opened from another device. CORE-038 needs a slow copy with long pauses, a Windows close event and a backup disk that returns after restart. CORE-040 tracks lookups that still need proof with the same path on two devices.
- **Storage.** Check VOL-010 and VOL-012 with real disks, including reused drive letters and an upgrade with existing tags. Test the cloud operations against live providers. FILE-014 and FILE-015 cover unseen replacements and remote deletion.
- **Clients.** Verify DESK-112 on Windows, MOB-030 after pairing and UI-002 with background notifications. DEV-009 still needs a stale data warning. DEV-011 tracks the remaining D-Bus dependency exception.
- **Imports.** Repeat ADAPT-033 with 20,000 notes on the original idle laptop. ADAPT-034 still needs a classifier decision and measured false positives and misses. The existing screening cannot establish that imported text is safe.

The [open work list](TODO.md) gives the order of the next sprints. The
[roadmap](ROADMAP.md#progress) groups every task by milestone.

## Follow-up, 2026-12-27

Reviewed again at `82914fc1d` (3.20.0 before its tag, #847). Counted on 2026-12-29 after #853: 525 tasks, 370 Done, 1 In Progress and 154 To Do. Every open
task has a sprint and a milestone. The probes and corrections below still describe 2026-12-22.

| Record | Correction |
|---|---|
| UI-002 | The only open task without a sprint. Now in S08, with the evidence of #778 in its checklist |
| DEV-011, VOL-010, MOB-030, UI-002 | In Progress without active work. Parked in To Do with the reason in each task |
| DEV-009 | Checked on a phone and after a host restart. Only the warning for old data is missing |
| NET-008, NET-017, MOB-022 | Described 3.17.0 as the current state |
| S08 to S11, S15, S18, S19 | Pull orders with finished tasks, and 31 open tasks that no text of their sprint named |
| TODO.md | 24 of its 34 tasks were Done. Written again with open work only |
| ROADMAP.md | Named S07 as the current window, kept M11 in Now and had no entry for 3.15.0 to 3.19.0 |
| FILE-011 to FILE-013 | New, from the review of #847 |

The 24 Done tasks without a checklist, the 14 Done parents with open children and the 18 cited paths that do not exist were
left as they are. The first two are explained in [Known gaps](#known-gaps). The paths belong to files that a task plans to create, or to
another repository.

## Repeat it

```bash
python3 .tasks/audit.py   # evidence, dependencies, sprint order, links, cited paths
just board-check          # references, invalid fields, generated tables, active limit
```

`audit.py` exits with 1 when a task contradicts its own checklist, a dependency is unknown, circular, open under a Done task,
later in the calendar or lower in priority, or a relative link is broken. The informational lists do not fail it.

## Coverage of the review

| Set | Count before | How it was reviewed |
|---|---|---|
| Open tasks | 106 | Outcome, acceptance test and checklist read, long designs in excerpts. Code presence was probed for the tasks in the table below. |
| Done tasks | 307 | By script only: checklist, dependencies, links and paths. Their claims were not tested again. |
| New tasks | 20 | Written from the code at `dc579357f` and the 3.17.0 device report. |

After the review there are 433 tasks: 307 Done, 2 In Progress and 124 To Do.

## Code probes for open tasks

"Absent" means that the search found nothing under the listed place. It does not prove that the feature exists elsewhere under
another name.

| Task | Probe | Result |
|---|---|---|
| NET-010 | `WingdropConfig` | One global `auto_accept`, no per-device choice |
| NET-013 | `WingdropSendJob` | `RESUMABLE = false`, drops in memory |
| MOB-022 | "wingdrop" in `apps/mobile` | Absent |
| VOL-001 | `PhysicalClass`, `LogicalClass` in `core/src` | Absent. `VolumeType`, `MountType` and `DiskType` exist |
| LOC-005 | `relative_path` in `core/src/infra/db` | Absent, as the criterion asks. `directory_paths` and `PathResolver` exist |
| INDEX-008 | Nesting in `core/src/location` and `core/src/ops/locations` | Absent |
| SHARE-002 to SHARE-007 | `core/src/ops/shares`, guest handler | Absent. `crates/share-protocol` has the contract only |
| CLOUD-001, CLOUD-002 | `core/src/service/cloud` | Absent |
| SEC-004, SEC-007 | Library role enum, sharing policy in `core/src` | Absent. The two role enums found belong to chat messages and APFS |
| SEC-011 | Backup or restore functions in `core/src/library` and `core/src/ops/libraries` | Absent |
| SHARE-004 | Custom relay configuration | Absent |
| INTG-020 | Shared provider trait | Absent |
| INTG-007, INTG-008 | Shared drives listing, change feed | Absent. File calls already send `supportsAllDrives` |
| INTG-024 | WebDAV | Absent |
| INTG-009 | Photos albums | List and upload operations exist, so the task is partly built |
| VSS-002 | Dispatch in `sidecar_manager.rs` | TODO still present |
| PLUG-002 | `host_wingdrive_call` | Present, with TODOs in job progress, state and interruption |
| CORE-027 | Wasmer version | Still pinned to `=7.1.0` |

## Corrected records

| Record | Correction |
|---|---|
| FILE-000, SEC-000, COV-00 | Child lists contradicted the task files |
| COV-07 | In Progress without active work. Parked, with current numbers |
| MOB-018 | One criterion checked from the physical-phone record. The acceptance test stays open |
| LOC-005 | One schema criterion checked |
| ADAPT-015 | Prerequisite that was not needed, still open, removed |
| INTG-001, RED-000 | Raised to High because a High task waits for them |
| TAURI-017 | Prerequisite REL-002 recorded and window moved after it |
| SHARE-005, CLOUD-002 | Old protocol and product names |
| VSS-002, VSS-006, INDEX-008, COV-07 | Source paths that moved |
| LSYNC-020, LSYNC-022, LSYNC-023, VSS-006 | Broken links, two of them to a path on another machine |
| S08, S09, S11, S13, S14 | Pull orders that listed finished tasks |

## Priority decisions

1. M10 is the only milestone in Now. It takes both active slots in S08 and S09.
2. M3 becomes Next. Much of its open work waits for certificates or store accounts, and shipped packages stay protected by the interrupt rule.
3. SEC-011 moves from S08 to S10. It is the only High task that Wingdrop delays, by two windows.
4. M6 to M9 keep their windows and order.

## Known gaps

- **Done tasks.** 24 have no checklist, so their files do not show what was accepted: ACT-000, CLI-000, CORE-000, CORE-008,
  CORE-011, CORE-012, CORE-013, CORE-015, DEV-000, DEV-001, JOB-000, LOC-000, LSYNC-000, LSYNC-008, LSYNC-009, LSYNC-012,
  LSYNC-020 to LSYNC-023, NET-000, SEC-005, VOL-000 and WATCH-000. They were left as they are.
- **Done parents with open children.** `audit.py` lists them. PLANNING.md allows it, so they were not reopened.
- **Device results.** The 3.17.0 matrix in NET-008 comes from another session. Six of twelve directions were never tried, no
  speed was measured and the reason for the one-sided iPhone pairing is unknown.
- **Causes read from code.** The Network tab flicker, the unsteady connection state, the server's drop folder and the
  throughput candidates were not reproduced. Each task starts by confirming its cause.
- **Work in progress.** Other sessions were changing Wingdrop, the phones and the side panels in the same checkout. That work was
  neither tested nor counted as progress.
- **Coverage target.** Resolved on 2026-12-22: desktop floor 92%, target 95%. The measured value is 92.1%, four lines above the floor.
- **External state.** Store accounts, certificates and the Google review were not checked. The winget submission was open on 2026-12-22.
- **Adapters.** Tasks that live in the registry repository were compared with their files here only.
