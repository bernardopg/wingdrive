---
id: SEARCH-001
title: Asynchronous SearchJob
status: In Progress
assignee: bernardopg
parent: SEARCH-000
priority: High
tags: [search, jobs, async, upstream-backlog]
whitepaper: Section 4.7
milestone: M5
sprint: S11
last_updated: 2026-12-13
---

## Description

Run file queries in the library job manager so Explorer can show early matches
and cancel a superseded query. Use the same ranking and filters as direct search.
SEARCH-002 and SEARCH-003 cover semantic ranking and vector storage.

## Acceptance Criteria

- [x] Dispatch a transient SearchJob through JobManager and return both IDs.
- [x] Run asynchronously and report progress, including cancellation.
- [x] Return the same ordered page, totals and facets as direct search.

## Evidence

See [runtime measurements](../../docs/ci/background-search.md) and the
[client lifecycle](../../docs/core/background-search.mdx). The integration tests
in core/tests/search_test.rs exercise dispatch, progress, cancellation and
page retrieval. Keep this task in progress until the pull request merges.
