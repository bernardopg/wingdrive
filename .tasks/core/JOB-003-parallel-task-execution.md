---
id: JOB-003
title: "Bound parallel job execution"
status: To Do
assignee: bernardopg
parent: JOB-000
priority: Medium
tags: [jobs, task-system, performance, parallelism]
whitepaper: Section 6.5
design_doc: docs/core/jobs.mdx
last_updated: 2026-12-14
milestone: M5
sprint: S07
depends_on: [RES-002]
---

## Outcome

Define concurrency per resource class, preserve dependencies and cancel siblings after a terminal failure.

Prerequisites: [RES-002](../core/RES-002-deep-scan-memory.md).

## Acceptance test

- [ ] Run independent and dependent jobs under a fixed limit. Verify maximum concurrency, fairness and a single terminal event after cancellation and restart.

## Delivery steps

1. Trace one copy job and identify independent units. Define per-volume limits and keep dependent metadata commits serialized.
2. Compare one, two and four workers over the same small-file and mixed-size datasets. Measure throughput, memory and foreground p95.
3. Propagate cancellation, error and progress through the parent job. Include checkpoint recovery and retries in the [job contract](../../docs/core/jobs.mdx).

## Release evidence

- [ ] Compare the final manifest with a serial reference after restart. No completed item runs twice.
- [ ] A failed child prevents destructive cleanup. Verify a slow volume cannot monopolize unrelated work.
- [ ] Publish raw samples and justify the default worker limit against RES-002.

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/JOB-003-parallel-task-execution.md)
