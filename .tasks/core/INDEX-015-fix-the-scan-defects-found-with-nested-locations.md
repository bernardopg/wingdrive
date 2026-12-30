---
id: INDEX-015
title: "Fix the scan defects found with nested locations"
status: Done
assignee: bernardopg
parent: INDEX-000
priority: Medium
milestone: M6
sprint: S10
tags: [indexing, database, bug]
related_tasks: [INDEX-008, WATCH-009]
last_updated: 2026-12-29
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

- [x] Write one failing test for each defect, and drop from the list what does not reproduce
- [x] Fix each one, with a migration for the unique index that keeps the entry with the tags
- [x] Test the three rules of INDEX-008 that no test covers: nested locations read for each batch of the sweep, the disk reported for the owner of the paths, and the watch restarted after the folder of a location changed

## Acceptance Criteria

- [x] Each defect that reproduced has a test that fails on the old code
- [x] An existing library with duplicate rows upgrades without losing a tag

## Evidence

#853, merged on 2026-12-29 as `197e99b23`. All seven defects reproduced, and none was dropped from the list. Each has a test that fails on the old code and passes now, in `indexing_test`, `nested_locations_test`, `database_migration_test` and the unit tests of the scan.

- One was worse than described: the check for changes made offline deleted the whole index of a location when its disk was away and the disk was not on record. `an_empty_mount_point_never_empties_a_location` covers it.
- The migration `m20261229_000004` merges the two rows of a file without an extension and adds a unique index. `duplicates_merge_into_the_entry_with_the_tags_on_every_device` runs the same rows in two orders, and `sync_backfill_test` upgrades two paired devices in either order. Tags, notes, favorites, pins and links stay.
- The three rules of INDEX-008 have tests in `nested_locations_test`. Each rule was broken on purpose, and its test failed.

The review found more of the same kind. It is in [INDEX-017](INDEX-017-keep-folders-and-inner-disks-right-in-the-index.md).
