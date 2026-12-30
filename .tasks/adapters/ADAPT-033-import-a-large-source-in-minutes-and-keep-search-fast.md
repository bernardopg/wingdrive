---
id: ADAPT-033
title: "Import a large source quickly and keep search fast meanwhile"
status: To Do
assignee: bernardopg
parent: ADAPT-000
priority: Medium
milestone: M8
sprint: S19
tags: [adapters, archive, search, performance]
related_tasks: [ADAPT-030, ADAPT-031]
last_updated: 2026-12-30
---

## Description

Measured on 2026-12-27 with 3.19.0 and an Obsidian vault of 20,000 notes (31 MB), on a laptop with an NVMe disk that was also compiling:

- The import took 15 minutes: about 6 to store the notes and 9 to screen and index them. Every record is a transaction of its own with a rollback journal.
- During the import a search takes 1 to 2 seconds in the median and up to 12 seconds, and other readers get `database is locked`.
- After the import the median is 58 ms for a whole word and 158 ms for a prefix of three letters (95th percentile 647 ms, up to 19,540 matches).
- The database has 161 MB, five times the size of the notes.

## Implementation Steps

- [x] Write many records in one transaction, also in the screening pass
- [x] Let searches read while an import writes
- [x] Show progress while a source has no finished import, instead of 0 items
- [ ] Repeat the measurement on an idle computer, before and after

## Acceptance Criteria

- [ ] 20,000 notes are imported and searchable in less than two minutes on the same computer
- [x] A search during the import answers in less than 200 ms in the median
- [x] An import that is stopped halfway continues without losing or repeating records

## Evidence (2026-12-30)

[PR #861](https://github.com/bernardopg/wingdrive/pull/861) merged as `26969dcfe`. The release build of import_bench imported 20,000 generated notes on an idle Linux VM with four Xeon vCPUs, 16 GB and ext4. The two baseline runs took 86.4 and 100.9 seconds. The three new runs took 10.0, 10.0 and 10.1 seconds. Median search latency during import fell from 130 and 113 ms to 11, 11 and 12 ms. The PR does not specify cache state. The import_test suite killed and resumed the process at six points. Repeat the comparison on the original laptop before closing this task.
