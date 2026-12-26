---
id: INDEX-015
title: "Fix the scan defects found with nested locations"
status: To Do
assignee: bernardopg
parent: INDEX-000
priority: Medium
milestone: M6
sprint: S10
tags: [indexing, database, bug]
related_tasks: [INDEX-008, WATCH-009]
last_updated: 2026-12-26
---

## Description

Defects that the sessions of WATCH-009 and INDEX-008 found by reading the indexer and did not change:

- A scan of a subfolder writes the size, dates and inode of that subfolder to the root entry of the location (`phases/processing.rs`)
- A rescan of a location whose files were all deleted returns early and keeps every entry (`phases/processing.rs`)
- After a location changes from `shallow` to `content`, a rescan does not hash files that did not change (`phases/processing.rs`)
- The parent cache finds folders by path alone, also those of other devices (`state.rs`)
- The first scan of a location without policies uses the built-in rules, and later scans use the rules of the library (`location/manager.rs`)
- The unique index of entries does not stop two rows for a file without an extension, because SQLite treats NULL as distinct (`m20251117_000002`)
- Files with the same inode count as hard links, so a folder total can be one file short until the next scan when a new file gets the inode of a deleted one (`phases/aggregation.rs`)

## Implementation Steps

- [ ] Write one failing test for each defect, and drop from the list what does not reproduce
- [ ] Fix each one, with a migration for the unique index that keeps the entry with the tags
- [ ] Test the three rules of INDEX-008 that no test covers: nested locations read for each batch of the sweep, the disk reported for the owner of the paths, and the watch restarted after the folder of a location changed

## Acceptance Criteria

- [ ] Each defect that reproduced has a test that fails on the old code
- [ ] An existing library with duplicate rows upgrades without losing a tag
