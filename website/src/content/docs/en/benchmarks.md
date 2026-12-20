---
title: Performance benchmarks
description: Read the indexing, search and directory copy measurements and repeat them on your machine.
order: 5.5
group: Using WingDrive
---

These tests cover development builds from December 20, 2026. They ran on Linux with an i7-1255U, 38.8 GiB of RAM and NVMe storage. They describe specific workloads. The numbers do not predict performance on a phone or a network drive.

## Indexing and memory

[Deep indexing with duplicates](/blog/indexing-memory/) used 207.7 MiB of resident memory after a minute at rest, down from 1,308 MiB for 1,000 files. If you compare your own library, record how many files share content, whether you use an optional vocabulary and how long the daemon has been idle. Peak memory during indexing is a different measurement.

The [indexing report](https://github.com/bernardopg/wingdrive/blob/d54961c30/docs/ci/indexing-budget.md) includes commands for shallow and deep scans and the filter correctness test in main.

## Experiments in PR #740

- [Search by tag](/blog/filtered-search/). Separate the first vector fill from repeat queries. For the latter, record the tag size and compare returned IDs against an independent list of expected matches.
- [Directory copies](/blog/resume-copy/). Measure browsing while copying. After a restart, compare relative paths and file digests. Check that a failed move leaves the originals intact.
- [Indexing on battery](/blog/battery-indexing/). Record both CPU time and elapsed time. The power signal was simulated. A lower CPU rate can mean a longer wait.

## Repeating a test

Use the revision linked in the [experiment report](https://github.com/bernardopg/wingdrive/blob/eabee574d4bcd5465fc05a2c4ee5bb9ab9d9a68e/docs/ci/job-search-replay.md). Build the debug CLI and daemon. Run the listed scripts with disposable libraries and keep their JSON output. Record other work running on the host. The p95 is the sample at or above 95% of sorted observations, rounded up to the next rank.

For example, listing a directory during deep indexing took 219 ms at p95 under contention and 47 ms in a lighter run. Only the latter met the 150 ms desktop target. The build also changed between runs. We cannot attribute the difference to code alone.
