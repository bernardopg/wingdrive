---
id: CORE-033
title: "Keep the library lock while its daemon runs"
status: Done
assignee: bernardopg
parent: CORE-000
priority: High
milestone: M3
sprint: S08
tags: [core, library, data-loss, bug]
related_tasks: [VSS-002, CORE-034, CORE-035]
last_updated: 2026-12-26
---

## Description

`LibraryLock::is_lock_stale` (`core/src/library/lock.rs`) treats a lock file older than one hour as stale and does not look at the process that holds it. Nothing renews the file while the daemon runs. After one hour a second daemon that gets the same data directory on another port can remove the lock and open the same library. Two daemons then write to one library, and since VSS-002 the second one also deletes the scratch files of the first.

Found while reading the code for VSS-002 and confirmed there. No run with two daemons was made.

## Implementation Steps

- [x] Reproduce it with two daemons on one data directory and a lock file older than one hour
- [x] Hold an operating system lock on the file, or renew it, so that age alone never frees a library
- [x] Keep the recovery after a crash, a restarted container with the same PID, and a reused PID on Windows

## Acceptance Criteria

- [x] A second daemon is refused while the first one runs, whatever the age of the lock
- [x] A library opens again at once after its daemon was killed, on Linux, Windows and in the container
- [x] Folders on a filesystem without locks give a clear error or keep today's behavior, and the docs say which

## Evidence (2026-12-26)

Merged in #828 at 5bb9429. Checked at 3efa54342 on Linux (Ubuntu 24.04), and the lock module on the Windows runner of CI.

The process that opens a library holds an operating system lock on `.winglibrary.lock` until it ends (`core/src/library/lock.rs`). The age of the file no longer counts. One correction to the description: two daemons on one data folder never got this far, because `secrets.redb` has its own lock. The defect needed two data folders and one library folder, such as a shared volume. Between two containers it took no hour, because both daemons are PID 1.

| Item | Proof |
|---|---|
| A second daemon is refused, whatever the age of the lock | `cargo test -p wing-core --test library_lock_test`: two real daemons and a lock file two hours old. The old code opens the library twice |
| The same between containers | By hand, two `ubuntu:24.04` containers with one library folder |
| Opens again at once after a kill, on Linux and in a container | The same suite with SIGKILL, and `docker kill` with `docker start`: open after 0.4 s |
| The same on Windows | `library::lock::tests` in the job "Rust Workspace (Windows)" of #828: 7 of 7 passed. One of them kills the process that holds the lock |
| A filesystem without locks | The daemon warns and follows the content of the lock file, without the age rule. A seccomp filter that refuses `flock` proves it. `docs/core/library.mdx`, "One Process at a Time", has a table per filesystem |

Limits: NFS and SMB were not mounted, so their rows in the docs come from documentation. macOS and phones only compiled. An older version that starts second still applies its own rule. This and the other gaps are in [CORE-035](CORE-035-close-the-gaps-around-opening-and-deleting-a-library.md).
