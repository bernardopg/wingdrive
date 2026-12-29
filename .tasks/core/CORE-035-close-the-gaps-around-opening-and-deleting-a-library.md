---
id: CORE-035
title: "Close the gaps around opening and deleting a library"
status: Done
assignee: bernardopg
parent: CORE-000
priority: Medium
milestone: M3
sprint: S11
tags: [core, library, bug]
related_tasks: [CORE-033, CORE-034]
last_updated: 2026-12-28
---

## Description

CORE-033 holds the lock of a library while its process runs. It found these gaps beside the lock and did not change them:

- A library that another process holds is not opened when that process ends, although the log says "auto-loaded when issue is resolved" (`load_all` in `core/src/library/manager.rs`). Observed for 10 seconds, with old and new code.
- A new library is built before its lock is taken, and its folder is not created exclusively (`create_library_internal`). A second daemon that watches the same folder could open it halfway. Found by reading.
- `Library::delete` releases the lock before it deletes the folder (`core/src/library/mod.rs`). Found by reading.
- `LibraryError::StaleLock` is never created.
- An older version that starts second still frees the lock after an hour, or at once from another container. Only an update of that version helps, and the release notes should say so.

## Implementation Steps

- [x] Try a refused library again after its owner ends, or stop promising it
- [x] Take the lock before the first file of a new library, and keep it until the last one of a deleted library is gone
- [x] Remove the unused error

## Acceptance Criteria

- [x] After the first daemon stops, the second one opens the library without a restart
- [x] Two daemons on one folder never show a library that is half created or half deleted
- [x] The upgrade notes tell people with a shared library folder to update every computer

## Device Checks (2026-12-27, release 3.19.0)

- The first gap is confirmed on NFS between two computers and on Windows: the second daemon opens the library only after a restart.
- The lock itself works on both, also after the owner was killed. On NFS it was free after at most 23 seconds.
- SMB shares have a defect of their own: [CORE-036](CORE-036-make-a-library-on-an-smb-share-safe-or-refuse-it.md).

## Evidence

#855, merged on 2026-12-28 as `43f6b7a35`. A library in use goes on a waiting list and opens when its owner ends (`core/src/library/manager/waiting.rs`). A new folder is locked and marked before anything else is in it, and a deletion ends with the lock (`core/src/library/folder.rs`). `LibraryError::StaleLock` is gone.

- `core/tests/library_lock_test.rs` runs real daemons on one folder: the second one opens the library when the first ends, a creation or deletion that was cut leaves nothing that opens, and a first start that was cut still ends with a library.
- A deletion of a linked library removes the link and keeps the files behind it. On a mount point it removes the files and leaves the empty folder. The second was also checked by hand with an ext4 image.
- After a deletion no statistics, watcher or copy of the library goes on, which was a defect report from the phone with 3.20.0.
- The upgrade note is in `docs/core/library.mdx` ("Update Every Computer That Shares a Folder") and in the changelog.

Not checked again on NFS and Windows with two computers. The rest of the findings is [CORE-038](CORE-038-stop-needless-statistics-and-protect-libraries-from-a-reset.md).
