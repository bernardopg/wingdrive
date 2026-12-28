---
id: FILE-011
title: "Replace a file with a folder on another device"
status: To Do
assignee: bernardopg
parent: FILE-000
priority: Low
milestone: M3
sprint: S11
tags: [files, copy, networking, bug]
related_tasks: [FILE-010]
last_updated: 2026-12-27
---

## Description

Found in the review of #847 (3.20.0) by reading the code. It was not reproduced yet.

Copy the folder `photos` to a paired device that has a regular file named `photos` at the destination, and choose Replace. The job accepts the answer, but only a local destination sets the old item aside. The receiver then tries to create the folder over the file, and the copy fails with "Could not make the folder". Nothing is lost: the old file stays. Between two folders of one device the same answer works, because the old file is set aside and comes back if the copy fails.

The code is `decide_on_any_device` and the stash in `core/src/ops/files/copy/job.rs`, and `create_folders` in `core/src/ops/files/copy/strategy.rs`.

## Implementation Steps

- [ ] Reproduce it with two daemons, and also the opposite case: a file that replaces a folder
- [ ] Let the receiver set the old item aside when Replace was chosen, and put it back if the copy fails
- [ ] When the other device runs a version that cannot do this, say so before the job starts

## Acceptance Criteria

- [ ] A folder replaces a file of the same name on another device, and every file has the right checksum
- [ ] A copy that is interrupted leaves the old file in place, or in the undo history
- [ ] Skip and Keep both still leave the old file alone
- [ ] Two versions: a 3.20 device gets a message that names the reason, not "Could not make the folder"
