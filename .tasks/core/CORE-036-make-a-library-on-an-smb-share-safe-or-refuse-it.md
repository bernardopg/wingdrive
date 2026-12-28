---
id: CORE-036
title: "Make a library on an SMB share safe, or refuse it"
status: To Do
assignee: bernardopg
parent: CORE-000
priority: High
milestone: M3
sprint: S11
tags: [core, library, network, bug]
related_tasks: [CORE-033, CORE-035, VOL-008, VOL-011, LSYNC-029]
last_updated: 2026-12-28
---

## Description

Found on 2026-12-27 with 3.19.0, two Linux computers and a Samba server (kernel client, SMB 3.1.1):

- With the default mount options no library can be created or opened: SQLite answers `database is locked` (code 5). SMB byte-range locks are mandatory and bound to the handle, so the connections of the same process block each other. A half created folder stays behind.
- With the mount option `nobrl` the library opens, but both computers open it at the same time. `flock` stays on each computer, so the lock of CORE-033 does not see the other one. The only sign is a log warning about a lock file that another device left behind.

The same test on NFS 4 is correct in both directions: the second computer is refused, and it can open the library after the first one ends or crashes.

The databases of a library use SQLite's write-ahead log on a network folder too (`core/src/infra/db/mod.rs`, `crates/archive/src/registry.rs`, and a backup turns it on for a source: `core/src/library/backup.rs`). Two computers share no memory for that log, so each can damage the database without an error. #861 solves this for the databases of the sources only (`crates/archive/src/network_folder.rs`).

## Direction

The owner decided on 2026-12-27 that several computers must be able to change one library at the same time, so a refusal alone is not enough. A better lock is not the way either: it would make people wait for each other, and SQLite does not support this use. Each computer keeps its own copy of the library, and the copies synchronize. The files stay on the share. Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md), approved on 2026-12-28.

## Implementation Steps

- [ ] Detect a network filesystem before the first file is written, and leave no folder behind after a failure
- [ ] When somebody creates or opens a library on a share, offer to keep it on this computer and to use the files of the share
- [ ] Copy an existing library from the share once and mark the original as moved. Do not rely on the lock: ask for a confirmation that the library is closed on every other computer, and name the ones that opened it last
- [ ] Copy the database with its log files, throw the copy away when one of them changed meanwhile, and run the integrity check of SQLite before the copy is used
- [ ] Compare the original at each start while the share is reachable, and tell the user about a later write from an older version
- [ ] On the second computer, offer to join the library through the first one
- [ ] Run the two-computer check again on SMB, with and without `nobrl`, and on NFS

## Acceptance Criteria

- [ ] No database file of a library is opened on a network share
- [ ] Two computers change one library at the same time while its files are on an SMB share, and both show both changes
- [ ] A library that was on a share keeps its tags, notes and UUIDs after the move, and the original stays readable
- [ ] With `nobrl`, a copy that starts while another computer writes to the library is refused, and a write after the copy is reported and not lost without a word
- [ ] `docs/core/library.mdx` says how to use a library from several computers
