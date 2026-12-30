---
id: FILE-019
title: "Keep the old cloud file until the new one is complete"
status: Done
assignee: bernardopg
parent: FILE-000
priority: High
milestone: M3
sprint: S11
tags: [files, copy, cloud, volume, bug]
related_tasks: [FILE-016, FILE-017, JOB-004]
last_updated: 2026-12-30
---

## Description

Four older defects, found during the work on #870 (FILE-016 and FILE-017):

- "Replace" on a cloud volume deletes the old item before the transfer starts. When the transfer then fails, neither file is there.
- A pause or a cancel is only seen between two selected items. It does not stop inside a folder or inside a file.
- `display_names` in `core/src/volume/backend/google/drive.rs` numbers files of one name in the order of their creation. The numbers move when one of these files goes, so a move of a folder with three or more of them reports the last ones as missing.
- `to_cloud_path` in `core/src/volume/backend/cloud.rs` sends `\` to the service on Windows for a path below a folder.

## Implementation Steps

- [x] Show each defect with a test that fails on the old code
- [x] Record for each backend whether a file over a file replaces by itself, and leave out the delete where it does
- [x] Put the old item aside where nothing replaces by itself, bring it back after a failure, and make it findable after a crash
- [x] Stop inside a folder and inside a file, and leave no partial file or open upload session where the service allows it
- [x] Give each listed item of a Drive folder one name that stays the same while a copy runs
- [x] Send `/` to the service on every system

## Acceptance Criteria

- [x] After an upload, a download and a cloud to cloud copy that fail in the middle, the old content can be read
- [x] A run that was killed in the middle leaves the old item where a person and a resumed run find it
- [x] A job that was paused inside a file and resumed gives the same result as one that never stopped
- [x] After a cancel the old file is still there
- [x] A Drive folder with four files of one name is moved whole

## Evidence (2026-12-30)

[PR #879](https://github.com/bernardopg/wingdrive/pull/879) merged as `67ab3eef1`. In cloud_copy_test, failed replacements and cancellation restored the old bytes. The restart test interrupted seven routes before and after each change with five conflict choices and compared files and counts. A move kept all four identically named files. The tests used simulated services and a local folder. They do not establish live provider behavior.
