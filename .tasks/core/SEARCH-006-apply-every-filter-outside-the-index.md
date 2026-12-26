---
id: SEARCH-006
title: "Apply every filter outside the index"
status: To Do
assignee: bernardopg
parent: SEARCH-000
priority: Medium
milestone: M3
sprint: S11
tags: [search, explorer, bug]
related_tasks: [RED-000, SEARCH-005]
last_updated: 2026-12-26
---

## Description

A search in a folder outside the index ignores the tag, location and favorite filters, so every file matches (`core/src/ops/search/ephemeral_search.rs`). RED-000 fixed only the filters about volumes and copies. Sorting a filtered view by type sorts by size, because the search has no such field (`useExplorerFiles.ts`).

## Implementation Steps

- [ ] Match no unindexed file with a filter that only the index can answer
- [ ] Add the type to the sort fields of the search

## Acceptance Criteria

- [ ] A tag, location or favorite filter in a folder outside the index lists no file that does not match
- [ ] Sorting a filtered view by type groups the files by type in both directions
