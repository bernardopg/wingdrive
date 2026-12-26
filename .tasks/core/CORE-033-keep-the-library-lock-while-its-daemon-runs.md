---
id: CORE-033
title: "Keep the library lock while its daemon runs"
status: To Do
assignee: bernardopg
parent: CORE-000
priority: High
milestone: M3
sprint: S08
tags: [core, library, data-loss, bug]
related_tasks: [VSS-002, CORE-034]
last_updated: 2026-12-26
---

## Description

`LibraryLock::is_lock_stale` (`core/src/library/lock.rs`) treats a lock file older than one hour as stale and does not look at the process that holds it. Nothing renews the file while the daemon runs. After one hour a second daemon that gets the same data directory on another port can remove the lock and open the same library. Two daemons then write to one library, and since VSS-002 the second one also deletes the scratch files of the first.

Found while reading the code for VSS-002 and confirmed there. No run with two daemons was made.

## Implementation Steps

- [ ] Reproduce it with two daemons on one data directory and a lock file older than one hour
- [ ] Hold an operating system lock on the file, or renew it, so that age alone never frees a library
- [ ] Keep the recovery after a crash, a restarted container with the same PID, and a reused PID on Windows

## Acceptance Criteria

- [ ] A second daemon is refused while the first one runs, whatever the age of the lock
- [ ] A library opens again at once after its daemon was killed, on Linux, Windows and in the container
- [ ] Folders on a filesystem without locks give a clear error or keep today's behavior, and the docs say which
