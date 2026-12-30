---
id: CORE-038
title: "Stop needless statistics and protect shared libraries from a reset"
status: To Do
assignee: bernardopg
parent: CORE-000
priority: High
milestone: M3
sprint: S11
tags: [core, library, data-loss, battery, bug]
related_tasks: [CORE-035, CORE-036]
last_updated: 2026-12-30
---

## Description

Found during #855 by reading the code, and older than it:

- The idle timeout of the statistics never fires. After the first change, every open library calculates its statistics every 5 seconds until it closes, also on a phone (`run_active_recalculation_cycle` in `core/src/service/statistics_listener/listener.rs`).
- **Data loss.** A reset deletes the whole data folder without the locks of the libraries. In a shared libraries folder it deletes libraries that another daemon has open (`core/src/ops/core/reset/action.rs`).
- A crash during a backup or a restore leaves a hidden folder forever (`.wing-backup-`, `.wing-restore-`).
- A library that somebody copies into the libraries folder is opened half a second after its folder appears, also when the copy is not finished.
- On Windows, closing a library can send an event for its folder after the close, and the folder watcher could open the library again. Not confirmed.

## Implementation Steps

- [x] Prove the needless statistics with a test, then let the idle timeout run out
- [x] Take the lock of each library before a reset deletes it, and name the ones that stay
- [x] Remove a hidden folder of a backup or restore that nobody writes any more
- [ ] Open a copied library only when it is complete
- [ ] Confirm or rule out the event after a close on Windows

## Acceptance Criteria

- [x] One change in a quiet library causes no statistics after the idle timeout
- [x] With two daemons on one libraries folder, a reset of one leaves the library that the other one has open
- [x] After a crash during a backup and during a restore, the next start leaves no hidden folder, and one that is in use stays
- [ ] A library copied slowly into the folder opens once, whole

## Evidence (2026-12-30)

[PR #863](https://github.com/bernardopg/wingdrive/pull/863) merged as `31ffcfff6`. The statistics_listener tests counted zero idle recalculations in ten minutes after the initial two. Linux tests covered resets with a locked library, interrupted backups and restores of 500 files, and a six-second copy. A writer that pauses for more than two seconds or starts before the daemon can still trigger an early open. Verify the close event on Windows. If the backup goes to the root of a removable disk and it is absent on restart, check for an abandoned .wing-backup- folder when it returns.
