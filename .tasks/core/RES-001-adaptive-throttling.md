---
id: RES-001
title: "Throttle background work against measured budgets"
status: To Do
assignee: bernardopg
parent: RES-000
priority: Medium
tags: [performance, mobile, core]
whitepaper: Section 6.5
milestone: M5
sprint: S07
last_updated: 2026-12-14
depends_on: [RES-002]
---

## Outcome

Use measured foreground latency and resource pressure to reduce indexing concurrency. Define explicit limits and recovery thresholds.

Prerequisites: [RES-002](../core/RES-002-deep-scan-memory.md).

## Acceptance test

- [ ] Replay a large scan during interactive search and a low-memory event. Compare p95 latency, peak RSS and throughput against RES-002 and confirm eventual completion.

## Engineering notes and existing criteria

## Description

Make background jobs like indexing and file transfers "good citizens" by implementing adaptive throttling. The system must monitor device status and automatically reduce its resource usage when the device is on battery power or under thermal pressure.

## Implementation Steps

1.  Integrate a cross-platform library to get real-time device status (power source, thermal state).
2.  Add hooks within the `JobExecutor` and `IndexerJob` to check this status.
3.  Implement logic to dynamically adjust resource usage, such as reducing the number of concurrent tasks or introducing delays between operations.

## Acceptance Criteria

- [ ] On battery power, background CPU usage is reduced by at least 50%.
- [ ] Indexing jobs are automatically paused or slowed when the system reports high thermal pressure.
