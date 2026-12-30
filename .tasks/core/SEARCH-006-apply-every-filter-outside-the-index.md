---
id: SEARCH-006
title: "Apply every filter outside the index"
status: Done
assignee: bernardopg
parent: SEARCH-000
priority: Medium
milestone: M3
sprint: S11
tags: [search, explorer, bug]
related_tasks: [RED-000, SEARCH-005]
last_updated: 2026-12-29
---

## Description

A search in a folder outside the index ignores the tag, location and favorite filters, so every file matches (`core/src/ops/search/ephemeral_search.rs`). RED-000 fixed only the filters about volumes and copies. Sorting a filtered view by type sorts by size, because the search has no such field (`useExplorerFiles.ts`).

## Implementation Steps

- [x] Match no unindexed file with a filter that only the index can answer
- [x] Add the type to the sort fields of the search

## Acceptance Criteria

- [x] A tag, location or favorite filter in a folder outside the index lists no file that does not match
- [x] Sorting a filtered view by type groups the files by type in both directions

## Evidence

#853, merged on 2026-12-29 as `197e99b23`.

- `search_test`: `filters_outside` lists every file on the old code, and only files that match now. A filter for a tag, a location or a favorite matches nothing outside the index. Its opposite, such as "not a favorite", matches every file there.
- `search_test`: `sorting_by_type` and `explorerViews.test.tsx` group the files in both directions and across pages. The type is the extension.
