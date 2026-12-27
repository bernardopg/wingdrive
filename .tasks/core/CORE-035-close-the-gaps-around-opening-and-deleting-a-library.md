---
id: CORE-035
title: "Close the gaps around opening and deleting a library"
status: To Do
assignee: bernardopg
parent: CORE-000
priority: Medium
milestone: M3
sprint: S11
tags: [core, library, bug]
related_tasks: [CORE-033, CORE-034]
last_updated: 2026-12-27
---

## Description

CORE-033 holds the lock of a library while its process runs. It found these gaps beside the lock and did not change them:

- A library that another process holds is not opened when that process ends, although the log says "auto-loaded when issue is resolved" (`load_all` in `core/src/library/manager.rs`). Observed for 10 seconds, with old and new code.
- A new library is built before its lock is taken, and its folder is not created exclusively (`create_library_internal`). A second daemon that watches the same folder could open it halfway. Found by reading.
- `Library::delete` releases the lock before it deletes the folder (`core/src/library/mod.rs`). Found by reading.
- `LibraryError::StaleLock` is never created.
- An older version that starts second still frees the lock after an hour, or at once from another container. Only an update of that version helps, and the release notes should say so.

## Implementation Steps

- [ ] Try a refused library again after its owner ends, or stop promising it
- [ ] Take the lock before the first file of a new library, and keep it until the last one of a deleted library is gone
- [ ] Remove the unused error

## Acceptance Criteria

- [ ] After the first daemon stops, the second one opens the library without a restart
- [ ] Two daemons on one folder never show a library that is half created or half deleted
- [ ] The upgrade notes tell people with a shared library folder to update every computer

## Device Checks (2026-12-27, release 3.19.0)

- The first gap is confirmed on NFS between two computers and on Windows: the second daemon opens the library only after a restart.
- The lock itself works on both, also after the owner was killed. On NFS it was free after at most 23 seconds.
- SMB shares have a defect of their own: [CORE-036](CORE-036-make-a-library-on-an-smb-share-safe-or-refuse-it.md).
