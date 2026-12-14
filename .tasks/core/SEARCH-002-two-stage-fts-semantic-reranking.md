---
id: SEARCH-002
title: Two-Stage FTS5 + Semantic Re-ranking
status: In Progress
assignee: bernardopg
parent: SEARCH-000
priority: High
tags: [search, fts, semantic-search, ai, upstream-backlog]
whitepaper: Section 4.7
milestone: M5
sprint: S11
last_updated: 2026-12-14
---

## Description

Implement the two-stage search process that combines fast FTS5 keyword filtering with more computationally expensive semantic re-ranking. This approach provides a good balance between performance and relevance.

## Implementation Steps

1.  Integrate FTS5 into the SQLite database for fast full-text search.
2.  Implement the first stage of the search, which uses FTS5 to quickly narrow down the search space.
3.  Implement the second stage, which takes the results from the first stage and re-ranks them based on semantic similarity.
4.  Develop the logic to combine the results from both stages into a single, relevance-ranked list.

## Acceptance Criteria

- [x] The system can perform fast keyword searches using FTS5.
- [x] The system can re-rank search results based on semantic similarity.
- [x] The two-stage search process is implemented and functional.

## Delivery evidence

The existing FTS5 candidate stage feeds a bounded relevance pass before
pagination. The daemon supports local bilingual topics and optional static
word vectors. SEARCH-003 owns persistent per-file vectors.

See [the Linux report](../../docs/ci/search-ranking.md) for the 23 regular
integration tests, two explicit runs, raw measurements, USB checks and
Explorer controls. The [usage guide](../../docs/core/background-search.mdx)
documents the CLI and model setup.
