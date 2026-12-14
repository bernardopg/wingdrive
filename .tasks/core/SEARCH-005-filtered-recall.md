---
id: SEARCH-005
assignee: bernardopg
parent: SEARCH-000
tags: [vdfs, search]
title: "Measure semantic recall beyond the candidate cap"
status: To Do
milestone: M5
sprint: S07
priority: Medium
last_updated: 2026-12-14
whitepaper: Section 4.7
depends_on: [SEARCH-003, RES-002]
---

## Outcome

Build a labeled bilingual corpus where relevant filtered results occur beyond the first 5,000 candidates. Compare exact matches, topics and optional word vectors.

Prerequisites: [SEARCH-003](../core/SEARCH-003-unified-vector-repositories.md), [RES-002](../core/RES-002-deep-scan-memory.md).

Start with [core/src/ops/search/repository.rs](../../core/src/ops/search/repository.rs), [core/tests/search_test.rs](../../core/tests/search_test.rs).

## Acceptance test

- [ ] Publish recall at 10, precision at 10, missed filtered IDs, p50 and p95 on 10k and 100k entries. Verify model changes invalidate old vectors and report the scan cost.

## Delivery steps

1. Generate labeled pairs with unrelated names, negative controls, two languages and late matching tags.
2. Use an exhaustive filtered scan as the oracle. Separate model startup, vector fill and warm reads.
3. Record memory and latency along with missed IDs. Decide whether filtering must precede candidate truncation.
