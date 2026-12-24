---
id: NET-016
title: "Measure Wingdrop throughput and remove the largest cost"
status: To Do
assignee: bernardopg
parent: NET-008
priority: Medium
milestone: M10
sprint: S09
tags: [networking, wingdrop, performance, benchmark]
last_updated: 2026-12-22
whitepaper: Section 4.5
depends_on: [MOB-022, NET-009]
---

## Outcome

Wingdrop speed is known per device pair, next to the speed of the link and of comparable tools, and one measured bottleneck is gone.

Prerequisites: [MOB-022](../mobile/MOB-022-send-accept-and-decline-drops-on-android-and-ios.md), [NET-009](NET-009-repair-pairings-that-only-one-device-remembers.md).

## Acceptance test

- [ ] Publish raw samples and a summary for the fixtures below, with versions, hardware, link, path kind and cache state. At least five runs per case, with median and spread.
- [ ] Attribute the time of the slowest Linux to Linux case to hashing, disk, encoding and network before changing code.
- [ ] The chosen change improves the median of its case beyond the measured spread, keeps digest verification and does not regress any other case or peak memory.

## Current state

No throughput was measured. Reading the code points to candidates, none confirmed:

- `strategy.rs` hashes each file before sending and again while streaming, opens a connection per file, and encodes,
  hashes and flushes every 64 KiB chunk.
- `file_transfer.rs` reopens, seeks and flushes the partial for each chunk, and sorts the list of received chunks each time.
- The job sends files one at a time, so latency dominates many small files.

- Measured on 2026-12-24 while testing [NET-013](NET-013-continue-an-accepted-drop-after-a-network-change-or-restart.md): 1 GiB of random data takes
  1579 MiB on the wire, because file chunks are serialized as arrays of numbers.

## Technical design

| Fixture | Purpose |
|---|---|
| 1 file of 1 KiB | Fixed cost of an accepted drop |
| 1 file of 100 MiB and one of 2 GiB, random data | Sustained throughput |
| 1,000 files of 64 KiB | Cost per file |
| 1 folder with 5 levels and 200 mixed files | Realistic folder |

Measure from acceptance to the verified final file, and report the waiting time apart. Use `iperf3` between the same hosts
as the ceiling of the link. Run LocalSend and Taildrop on the same pairs and files where they install, and state their
versions. Record CPU, peak resident memory and, on phones, temperature and battery state. Compare direct paths with direct
paths, and report relay paths separately.

## Implementation steps

- [ ] Add a benchmark script beside `scripts/tests/two_host_nearby.py` that writes JSON Lines
- [ ] Record the baseline on the 3.17.0 protocol before any change
- [ ] Profile the slowest Linux case and pick one bottleneck
- [ ] Change it behind the current wire format, or negotiate a version
- [ ] Publish the method and results in `docs/ci/`, with failed attempts

## Limits

One phone model per platform does not describe all phones. Report the results as these devices on this network.
