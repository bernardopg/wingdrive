---
id: SEARCH-000
title: "Make retrieval quality measurable"
status: To Do
assignee: bernardopg
priority: Medium
tags: [epic, search, ai, fts]
whitepaper: Section 4.7
milestone: M5
sprint: S07
last_updated: 2026-12-14
depends_on: [SEARCH-003]
---

## Outcome

Track literal, substring and related-file retrieval separately. The daemon already supports jobs and stored vectors.

Prerequisites: [SEARCH-003](../core/SEARCH-003-unified-vector-repositories.md).

## Acceptance test

- [ ] Replay a fixed query set through direct and background paths. Compare ordered IDs, filter counts and time to first and final page.
