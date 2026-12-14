---
id: RES-002
assignee: bernardopg
parent: RES-000
tags: [vdfs, res]
title: "Isolate deep indexing memory and I/O costs"
status: To Do
milestone: M5
sprint: S07
priority: High
last_updated: 2026-12-14
whitepaper: Section 6.5
depends_on: [SEARCH-003]
---

## Outcome

The Linux experiment in docs/ci/vector-search.md measured 1.55 to 1.67 GiB for the entire daemon after indexing. Separate indexing, vocabulary load and vector fill before choosing an optimization.

Prerequisites: [SEARCH-003](../core/SEARCH-003-unified-vector-repositories.md).

Start with [core/benchmarks](../../core/benchmarks), [core/src/ops/indexing](../../core/src/ops/indexing), [docs/ci/vector-search-results.json](../../docs/ci/vector-search-results.json).

## Acceptance test

- [ ] Repeat with 1,000 and 10,000 files. Publish per-phase RSS, CPU, bytes read and elapsed time for shallow and deep runs. Include a no-model control, three repeats and memory after idle.

## Delivery steps

1. Reproduce the 1k workload on a clean profile. Sample RSS before and after each indexing phase and after 60 seconds idle.
2. Repeat with distinct content and repeated content, then scale to 10k. Record hardware, cache state and model checksum.
3. Plot time series and propose a budget for RES-001. Attribute growth only where isolated controls agree.
