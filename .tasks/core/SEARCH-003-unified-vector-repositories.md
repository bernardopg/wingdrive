---
id: SEARCH-003
title: Unified Vector Repositories
status: In Progress
assignee: bernardopg
parent: SEARCH-000
priority: High
tags: [search, vector-search, ai, repositories, upstream-backlog]
whitepaper: Section 4.7
milestone: M5
sprint: S11
last_updated: 2026-12-14
---

## Description

Retrieve related local files by name and content without requiring a literal
filename match. Keep the derived index inside the library encryption boundary.

## Implementation Steps

1. Store vectors per location and entry in the library database.
2. Combine topic and term similarity with optional local word vectors.
3. Fill missing records on demand and invalidate changed entries in SQLite.
4. Route direct and background searches through the same repository.

## Acceptance Criteria

- [x] Generate and persist file vectors. See `repository_content_scope_cache_and_invalidation` and the protected library smoke test.
- [x] Reuse stored vectors for similarity queries. See the [Linux measurements](../../docs/ci/vector-search.md) and warm-query insert guard.
- [x] Support semantic mode in Explorer, CLI and SearchJob. See `repository_background_search_and_pagination` and `searchQuery.test.ts`.

## Limits

Search scans vectors in local indexed locations. Shallow indexing uses metadata.
Deep indexing reads bounded text. The first request fills missing vectors in
batches. The [search guide](../../docs/core/background-search.mdx) describes the
5,000-candidate cap and optional model. Profile the whole daemon during deep
indexing before drawing conclusions about peak memory or larger collections.
