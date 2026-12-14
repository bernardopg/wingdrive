---
title: "How soon can you see a match among 1.1 million files?"
description: "We timed the first preview and the final page separately on Linux with an NVMe drive and a USB hard disk."
date: "2026-12-13"
category: benchmarks
---

You can often recognize the right filename before search finishes. To measure how much earlier that becomes possible, we timed four milestones for the same `ledger` query.

## When results became available

Across the library, the daemon made the first page available in **15.75 ms** and the final answer in **217.49 ms**. The client still has to draw the list. These timings measure data availability.

| Scope | Preview | Final | Direct search |
| --- | ---: | ---: | ---: |
| NVMe | 18.29 ms | 406.55 ms | 399.63 ms |
| USB disk | 14.56 ms | 64.69 ms | 64.05 ms |
| Library | 15.75 ms | 217.49 ms | 257.58 ms |

Each number is the median of five runs per scope. Median receipt times ranged from 4.47 to 4.71 ms across the three scopes. The receipt tells you the job entered the queue.

## Why did the USB query finish first?

The NVMe held 1,000 folders and the NTFS disk held 100. Each folder contained 999 invoice files and one ledger file. The library database lived on NVMe. The difference in workload rules out a direct comparison of drive speeds.

The preview uses FTS5 prefix matches. The final page includes matches inside words and may change the order. We used a SEARCH-001 debug build with shallow indexing. An earlier run during local compilation recorded delays above six seconds.

[Read the raw data, chart and reproduction steps](https://github.com/bernardopg/wingdrive/blob/6c76b57/docs/ci/background-search.md).
