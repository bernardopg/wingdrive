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
related_tasks: [CORE-033, CORE-035, VOL-008]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0, two Linux computers and a Samba server (kernel client, SMB 3.1.1):

- With the default mount options no library can be created or opened: SQLite answers `database is locked` (code 5). SMB byte-range locks are mandatory and bound to the handle, so the connections of the same process block each other. A half created folder stays behind.
- With the mount option `nobrl` the library opens, but both computers open it at the same time. `flock` stays on each computer, so the lock of CORE-033 does not see the other one. The only sign is a log warning about a lock file that another device left behind.

The same test on NFS 4 is correct in both directions: the second computer is refused, and it can open the library after the first one ends or crashes.

## Implementation Steps

- [ ] Decide with the owner: refuse a library on SMB, or prove a lock that both computers see
- [ ] Detect the filesystem before the first file is written, and leave no folder behind after a failure
- [ ] Say in the message that the share is the cause and what to do
- [ ] Run the two-computer check again on SMB, with and without `nobrl`

## Acceptance Criteria

- [ ] Two computers never have one library of an SMB share open at the same time
- [ ] A library that cannot live on a share is refused with the reason, and no folder stays
- [ ] `docs/core/library.mdx` says what happens on SMB, as measured
