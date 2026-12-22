---
id: LOC-005
title: "Project virtual locations without duplicating entries"
status: To Do
assignee: bernardopg
parent: LOC-000
priority: Medium
tags: [core, vdfs, database, refactor]
whitepaper: Section 4.1
milestone: M6
sprint: S10
last_updated: 2026-12-22
depends_on: [INDEX-008]
---

## Outcome

Define membership, addressing and permission inheritance over existing indexed roots.

Prerequisites: [INDEX-008](../core/INDEX-008-nested-locations-support.md).

## Acceptance test

- [ ] Move a source and remove a virtual view. The underlying bytes and tags survive. Reject cycles and prevent navigation outside the authorized scope.

## Engineering notes and existing criteria

## Description

A "Location" should not be a rigid, physical path on a disk. It should be a virtual, named pointer to any directory `Entry` in the VDFS.

## Implementation Notes

- [cite_start]The implementation should follow the detailed plan in the **VIRTUAL_LOCATIONS_DESIGN.md** [cite: 5552-5564] document.
- [cite_start]**Drop `relative_path` column** from the `entries` table[cite: 5555].
- [cite_start]**Create `directory_paths` table** to act as a denormalized cache for directory path strings [cite: 5555-5556].
- [cite_start]**Modify `locations` table schema** to store a reference to an `entry_id` instead of a string path[cite: 5559].
- [cite_start]Update indexing and move logic to populate and maintain the `directory_paths` table transactionally [cite: 5560-5561].
- [cite_start]Create a centralized `PathResolver` service to reconstruct full paths on demand[cite: 5563].

## Acceptance Criteria

- [ ] A user can create a "Location" that points to any directory `Entry`, regardless of its physical path.
- [x] The `relative_path` column is successfully removed from the database schema.
- [ ] Path reconstruction for files is performant, leveraging the `directory_paths` cache.
- [ ] [cite_start]Moving a directory correctly updates its path in the cache and triggers a background job to update descendant paths[cite: 5562].

## Planning review, 2026-12-22

`relative_path` appears in no entity or migration under `core/src/infra/db` at `dc579357f`, and `directory_paths`, `PathResolver` and
`locations.entry_id` exist. Virtual membership, the performance claim and the acceptance test are not proven.
