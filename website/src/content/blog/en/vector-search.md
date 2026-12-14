---
title: "Finding a payment record when the filename gives no clues"
description: "We searched 1,000 numbered files for invoice and timed the cost of building and reusing vectors on Linux."
date: "2026-12-14"
category: benchmarks
---

You remember saving a payment record. The file is called `opaque-000009.txt`. In our test it held just two Portuguese words, “pagamento boleto”. We searched for `invoice`, a word missing from both the name and the text.

Normal search returned zero files. Similarity search found **all 100 payment records** among 1,000 files. The other 900 contained the word “guitar”. All ten results on the first page were relevant on both NVMe and a USB hard disk.

## What does the first search cost?

The first query read the files and saved a numerical representation of each one in the library. We repeated the query 11 times to measure the cost of reusing that data.

![First query and median of the next 11 on NVMe and USB](/img/vector-search-en.svg)

| Disk | First | Median |
|---|---:|---:|
| NVMe | 310.30 ms | 36.23 ms |
| USB | 387.58 ms | 40.95 ms |

We used debug builds of the CLI and daemon on Linux. The database stayed on NVMe for both runs. The vocabulary was already in memory. Deep indexing ran before the timed queries and took 131.53 seconds on NVMe and 127.90 seconds on USB. The OS could cache files. One run per device cannot tell us which disk is faster.

Vector payloads took 425,800 bytes per library before indexes and database page overhead. Resident memory for the entire daemon reached 1.55 to 1.67 GiB after indexing and searching. We need to profile the indexing stages separately to explain that footprint.

## What happens when a file changes?

We restarted the daemon, edited one payment record, deleted another, renamed a third and added a new one. Search returned the expected 99 files in both libraries. The initial background search also returned the same first-page IDs as the direct query.

## Try it

In a build with SEARCH-003, open **Filters** in Explorer and choose **Similar names and text**. From the CLI, run `wing search files invoice --mode semantic`. Shallow indexing uses filenames. Deep indexing also allows search to use extracted text or read the first 16 KiB of supported text files.

The built-in vocabulary already connects “invoice” and “pagamento”. This result measures a known relationship. In a separate test, word vectors exported from MiniLM let us find `sea.txt` by searching for `ocean`. The optional model works with individual words and loses sentence order.

See the [method and reproduction data](https://github.com/bernardopg/wingdrive/blob/main/docs/ci/vector-search.md).
