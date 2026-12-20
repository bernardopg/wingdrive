---
id: SRCH-000
title: "Make search scope and ranking visible"
status: In Progress
assignee: bernardopg
parent: UI-000
priority: Medium
tags: [search, interface]
whitepaper: Section 4.7
last_updated: 2026-12-20
milestone: M5
sprint: S07
---

## Outcome

Keep filters and ranking stable while changing folders, queries and result pages.

See docs/ci/search-workspace.md for the CLI and Explorer replay.

## Acceptance test

- [x] Replay the same search through the toolbar and CLI. Compare IDs, ordering and result counts after cancellation and restart.

## Engineering notes and existing criteria

## Description

Current state: the Explorer top-bar search, debounce, backend query, and shared grid/list/media result rendering are implemented. Keyword operators, saved searches, optional local history and semantic mode share this interface.

Build the search interface with support for full-text search, filters, and semantic search. Displays results in grid/list views with highlighting.

## Features

- Global search bar in top bar
- Real-time search as you type
- Filters (file type, date, size, tags, location)
- Search operators (AND, OR, NOT, quotes)
- Saved searches
- Search history
- Semantic search integration

## Implementation Notes

- Integrates with SEARCH-000 backend
- Uses async search jobs for large queries
- Debounced input for performance
- Results virtualized for large result sets
- Highlight matching terms

## Acceptance Criteria

- [x] Search bar in top bar
- [x] Real-time results as you type (debounced)
- [x] Filter panel with common filters
- [x] Search operators work correctly
- [x] Save searches for reuse
- [x] Search history dropdown
- [x] Semantic search option (if enabled)
- [x] Results in grid/list view
- [x] Click result to open/preview
- [x] Performance with 100k+ indexed files

## Linux audit (2026-12-13)

Explorer applied the extension filter, opened a selected result with Space and returned 103 matches on a real USB location with 100,004 files. See docs/ci/background-search.md for the larger benchmark.
