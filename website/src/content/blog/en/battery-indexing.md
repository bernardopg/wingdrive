---
title: "What does slower indexing on battery cost?"
description: "Across three tests with frequent queries, CPU rate fell by 62% to 68%. Indexing took about three minutes."
date: "2026-12-20"
category: engineering
---

Development experiment [#740](https://github.com/bernardopg/wingdrive/pull/740).

Imagine opening a library on your laptop while WingDrive indexes a thousand files. Even before you type, the interface may ask for an updated list of locations. We requested that list every half second to measure the cost.

## Two libraries on one CPU

In each pair, two processes shared one logical CPU and used separate libraries. One received a simulated battery discharge signal. The other kept normal power detection. We alternated the launch order and waited for both to finish.

In the first attempt one pair cut CPU rate by just 42.7%, below our 50% target. The revision lengthened pauses after recent searches or listings and fetched paths and devices in a single SQLite query.

## Trading time for CPU

Across three polling runs the daemon used **62.3% to 68.3% less CPU per second**. Controls took 42 to 49 seconds. With simulated discharge the same jobs took 172 to 190 seconds.

We measured CPU time per second of wall time. Battery life needs an energy measurement on the device. Host load varied too, so we cannot separate the effect of pacing from that of the new query.

## Test conditions

We used a Linux debug build on an i7-1255U with 38.8 GiB of RAM, an NVMe SSD and a warm page cache. Other workloads shared the host. [Method and raw data](https://github.com/bernardopg/wingdrive/blob/eabee574d4bcd5465fc05a2c4ee5bb9ab9d9a68e/docs/ci/job-search-replay.md).
