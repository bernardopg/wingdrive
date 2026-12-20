---
title: "Finding ten invoices among 100,000 files"
description: "With a selective tag and a warm index, p95 for “fatura” fell from 4,442 to 92 ms in the optional vocabulary test."
date: "2026-12-20"
category: benchmarks
---

Development experiment [#740](https://github.com/bernardopg/wingdrive/pull/740).

We hid ten relevant documents beyond the first 5,000 candidates. Ten more files with the same tag were about guitars. Filenames gave no clues. Search had to match the content and respect the tag.

## Getting the right files first

The [first fix](https://github.com/bernardopg/wingdrive/pull/739) applied the filter before limiting candidates. Semantic search found all ten documents in the top ten. Reading vectors that the tag would discard still took time.

The next experiment passes up to 512 eligible IDs directly to SQLite. Larger sets and exclusion-only filters still use a batched scan.

## How long does a repeat search take?

With 100,000 records and the optional vocabulary, p95 for “fatura” fell from 4,442.31 to **92.03 ms**. For “invoice” it went from 3,110.07 to 87.59 ms. Using built-in topics, “fatura” went from 2,496.23 to 162.14 ms. Precision and recall at ten stayed at 100% on this synthetic dataset.

The p95 here is the slowest of 11 warm repetitions. The first unfiltered vector fill still took 27 to 29 seconds. That wait matters when you have just built the index.

## Test conditions

We used a Linux debug build on an i7-1255U with 38.8 GiB of RAM, an NVMe SSD and a warm page cache. Other workloads shared the host. [Method and raw data](https://github.com/bernardopg/wingdrive/blob/eabee574d4bcd5465fc05a2c4ee5bb9ab9d9a68e/docs/ci/job-search-replay.md).
