---
id: SRCH-004
title: "Explain search availability, cancellation and fallback"
status: To Do
assignee: bernardopg
parent: SRCH-000
priority: High
milestone: M5
tags: []
last_updated: 2026-12-14
sprint: S07
whitepaper: Section 4.7
depends_on: [SEARCH-003, SEARCH-002]
---

## Outcome

The Explorer toggle already ships in #729. Expose indexed, name-only, deep text and unindexed states before submitting a query.

Prerequisites: [SEARCH-003](../core/SEARCH-003-unified-vector-repositories.md), [SEARCH-002](../core/SEARCH-002-two-stage-fts-semantic-reranking.md).

## Acceptance test

- [ ] Cancel a cold search, change folders and submit again. Only the last query may update results or facets. An unindexed folder explains keyword fallback in English and Portuguese.

## Test matrix

- [ ] Open an indexed folder, an unindexed folder and an offline location. Show the available scope and distinguish cached vectors from a live content read.
- [ ] Exercise cold and warm requests with and without the optional vocabulary. Keep the keyword action accessible and avoid promising sentence inference.
- [ ] Switch to another library while a background query is in flight. Assert no stale results or history crosses libraries. Verify keyboard focus and both locales in the native shell.

See [Explorer query construction](../../packages/interface/src/routes/explorer/hooks/searchQuery.ts) and the [search contract](../../docs/core/background-search.mdx).

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/interface/SRCH-004-expose-optional-semantic-search-in-explorer.md)
