---
title: "What happens when a directory copy stops halfway?"
description: "We paused a 1,200-file copy and restarted the daemon. The 14 files already written kept their on-disk identities."
date: "2026-12-20"
category: tests
---

Development experiment [#740](https://github.com/bernardopg/wingdrive/pull/740).

The first test exposed an extra folder. When the daemon resumed the copy, it nested the source folder inside the destination again. Counting files alone would have missed the error.

## Checking names, contents and destinations

After the fix we compared every path and SHA-256 digest against the original manifest. All 1,200 matched. The 14 files completed before the pause kept their Linux inodes. We observed a single completion event.

In a separate move test we placed a directory where a file needed to go. The move failed and preserved all 1,200 originals. The check found no staging files left behind.

## How many concurrent writes?

We copied 400 files. Every twentieth file was 2 MiB and the rest were 4 KiB. One, two and four concurrent writers delivered 201, 231 and 221 files per second. The p95 for listing another directory was 113, 126 and 160 ms respectively.

Two writers per volume gave the highest throughput on this mix and kept browsing below the 150 ms target. Host pressure varied too much in the small-file run to draw the same conclusion there.

## Test conditions

We used a Linux debug build on an i7-1255U with 38.8 GiB of RAM, an NVMe SSD and a warm page cache. Other workloads shared the host. [Method and raw data](https://github.com/bernardopg/wingdrive/blob/eabee574d4bcd5465fc05a2c4ee5bb9ab9d9a68e/docs/ci/job-search-replay.md).
