---
title: "Why did a thousand duplicate files take up 1.3 GiB?"
description: "Daemon memory fell 84% after deep indexing. The clue was in the notifications sent to Explorer."
date: "2026-12-20"
category: benchmarks
---

Merged into main [#739](https://github.com/bernardopg/wingdrive/pull/739).

Our test used a thousand filenames and just two different file contents. After a minute at rest, the daemon still held 1,308 MiB of resident memory (RSS). Memory started growing before search vectors were built.

## A path for every copy

When the daemon told Explorer that a file had changed, it gathered the other paths with matching content. With 900 identical files, each notification could repeat hundreds of paths. Every copy added another round of work.

When a batch would expand to more than 1,024 path references, the daemon now sends a group notification. Explorer fetches a fresh listing. You can still open the details of each file.

## Measuring the change

After a deep scan without the optional vocabulary and 60 seconds at rest, RSS fell to **207.7 MiB**. The original run took 368.34 seconds. The median of three runs after the fix was 12.7 seconds. We have only one baseline run and host load varied, so treat timing as indicative.

The matrix covered 48 runs with a thousand or ten thousand files, distinct or repeated content, two indexing modes and two vocabulary settings. The 84% reduction applies to the thousand-file duplicate case.

## Test conditions

We used a Linux debug build on an i7-1255U with 38.8 GiB of RAM, an NVMe SSD and a warm page cache. Other workloads shared the host. [Method and raw data](https://github.com/bernardopg/wingdrive/blob/d54961c30/docs/ci/indexing-budget.md).
