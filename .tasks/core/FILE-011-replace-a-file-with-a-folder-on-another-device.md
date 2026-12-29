---
id: FILE-011
title: "Replace a file with a folder on another device"
status: Done
assignee: bernardopg
parent: FILE-000
priority: Low
milestone: M3
sprint: S11
tags: [files, copy, networking, bug]
related_tasks: [FILE-010]
last_updated: 2026-12-28
---

## Description

Found in the review of #847 (3.20.0) by reading the code. It was not reproduced yet.

Copy the folder `photos` to a paired device that has a regular file named `photos` at the destination, and choose Replace. The job accepts the answer, but only a local destination sets the old item aside. The receiver then tries to create the folder over the file, and the copy fails with "Could not make the folder". Nothing is lost: the old file stays. Between two folders of one device the same answer works, because the old file is set aside and comes back if the copy fails.

The code is `decide_on_any_device` and the stash in `core/src/ops/files/copy/job.rs`, and `create_folders` in `core/src/ops/files/copy/strategy.rs`.

## Implementation Steps

- [x] Reproduce it with two daemons, and also the opposite case: a file that replaces a folder
- [x] Let the receiver set the old item aside when Replace was chosen, and put it back if the copy fails
- [x] When the other device runs a version that cannot do this, say so before the job starts

## Acceptance Criteria

- [x] A folder replaces a file of the same name on another device, and every file has the right checksum
- [x] A copy that is interrupted leaves the old file in place, or in the undo history
- [x] Skip and Keep both still leave the old file alone
- [x] Two versions: a 3.20 device gets a message that names the reason, not "Could not make the folder"

## Evidence

#856, merged on 2026-12-28 as `10b180ac0`. With Replace, the device that writes sets the old item aside and puts it back when the copy fails or is cancelled, in both directions.

- `core/tests/folder_copy_test.rs` replaces a file with a folder and a folder with a file, as a push and as a pull, and undo brings the old item back. Skip and Keep both leave it alone.
- When an answer gets lost or a begin comes after its end, the old item returns to its place (`an_item_without_an_answer_is_taken_back` with two devices).
- A device with 3.20.0 gets the reason before the copy starts.
