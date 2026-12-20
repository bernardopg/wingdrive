# Directory jobs and search under load

## Reproduce

Run from the checkout on Linux. Use a debug build for the worker limit and
battery overrides. The scripts launch local daemons with disposable library
and data directories. Each daemon uses the same disk as the checkout.
Set MODEL to the [vocabulary used in the initial measurements](indexing-budget.md).
Leave WINGDRIVE_SEARCH_VECTORS and WINGDRIVE_BENCH_PRESSURE unset.

```bash
cargo build --bin wing --bin wing-daemon
python3 scripts/tests/copy_lanes.py --count 400
python3 scripts/tests/copy_lanes.py --recovery
python3 scripts/tests/interactive_replay.py --runs 20 --load 1000
for count in 10000 100000; do
  python3 scripts/tests/filtered_recall.py "$count" "$MODEL"
done
python3 scripts/tests/battery_replay.py
```

Measurements on 2026-12-20 used the same Linux i7-1255U, NVMe SSD and
38.8 GiB of RAM as the original indexing tests. Builds and other daemons
shared the host. Wall times reflect contention. The kernel page cache was
warm. Reported p95 is the nearest rank. Short runs have few samples.

## Restart and fault injection

The [restart trace](job-search/recovery.jsonl) uses the real job service,
a streaming directory copy with verification enabled, and 1,200 files.
On the original daemon, restarting the paused job created an extra input
directory under the output. After the fix all names and SHA-256 digests
matched the serial input manifest. The 14 files present at pause retained
their inodes. The daemon reported one completion after restart. A separate
cancelled job emitted one cancellation. Neither reported a second terminal
event during the observation window.

A directory placed where one child needed to publish a file forced a move
failure. All 1,200 originals survived and the test found no staged files.
The lane tests exhaust the permits on one endpoint, check that a different
volume can progress, then verify FIFO ordering and reverse-route deduplication.
This tests scheduling without a second physical disk.

## Interactive budgets

These are engineering targets for this workload. Recalibrate on device
before applying a mobile limit in production. RSS refers to the daemon on
desktop and the additional embedded core footprint on mobile. The write
budget applies to index maintenance on this small text corpus. It excludes
the bytes a user explicitly asks to copy.

| Profile | Peak RSS | Index writes per second | Browse p95 | Cancel acknowledgement p95 |
| --- | ---: | ---: | ---: | ---: |
| Desktop, 10k files | 400 MiB | 8 MiB | 150 ms | 100 ms |
| Mobile, 1k files, proposed | 192 MiB | 2 MiB | 150 ms | 100 ms |

The [interactive trace](job-search/interactive.jsonl) stores each sample as
browse ms, cancel and confirm ms, terminal phase and RSS in KiB. Each pass
listed the same 25 files by CLI and submitted the same semantic query over
a fixed 300-file location 20 times. The second pass indexed another 1,000
files in deep mode. The script checks that indexing was active through the
last sample and waits for completion. A completed query can win the race
with cancellation. It must then report Complete and reject cancellation.

| Workload | Browse p50 / p95 ms | Cancel p50 / p95 ms | Cancelled / already complete | Sampled peak MiB |
| --- | ---: | ---: | ---: | ---: |
| Foreground only | 46.24 / 53.25 | 25.61 / 32.26 | 3 / 17 | 177.3 |
| With indexing | 82.74 / 219.46 | 37.92 / 65.19 | 15 / 5 | 179.0 |

Physical reads were zero in both windows. The daemon wrote 8,192 bytes
in 1.678 seconds and 983,040 bytes in 3.451 seconds respectively. The
desktop browse target was missed under contention. Browse times include a
fresh CLI process. Cancellation uses two RPCs. The current budget responds
to pressure and slow persistent searches at batch boundaries. It cannot
preempt an active SQLite transaction. Under saturation, directory reads
can wait for a writer even while cancellation stays within the target.
Mobile values are proposals without a hardware replay.

## Search equivalence

The first three rows of the interactive trace contain 20 runs per query,
alternating which path ran first. Both paths used a location scope, a txt
filter and relevance ordering. The script checks ordered file IDs, total
count and every facet against the direct response on every run. It measures
the first nonempty snapshot and final response from the time of dispatch.
A single-page response can serve both. All 60 comparisons matched.

| Query | Mode | Hits | Direct p50 / p95 ms | First p50 / p95 ms | Final p50 / p95 ms |
| --- | --- | ---: | ---: | ---: | ---: |
| ledger, literal | Fast | 20 | 20.93 / 25.27 | 26.36 / 32.22 | 26.37 / 32.23 |
| edge, substring | Normal | 20 | 19.14 / 25.25 | 28.60 / 33.96 | 28.61 / 33.97 |
| invoice, related Portuguese text | Semantic | 30 | 24.68 / 29.87 | 33.39 / 40.92 | 33.39 / 40.93 |

## Selective tag search

The [original query](filtered-recall.jsonl) materialized every vector in
scope before checking the tag. For small inclusions the revised query binds
the eligible IDs in SQLite, retaining the location and cursor constraints.
The cap of 512 IDs leaves room for the remaining bind parameters. Larger
sets and exclusions alone still use the bounded scan.

[Raw results](job-search/selective.jsonl) include both sizes, both languages,
model identifiers, negative controls, peak RSS and missed IDs. The fixture
places its relevant rows after the first 5,000 candidates. Both precision
and recall at ten stayed at 1.0 on every semantic query. Name-only search
returned no matches as expected. Switching models replaced all vector rows.

| 100k records | Before p95 ms | After p50 ms | After p95 ms |
| --- | ---: | ---: | ---: |
| Topics, invoice | 1846.15 | 70.90 | 94.49 |
| Topics, fatura | 2496.23 | 80.29 | 162.14 |
| Vocabulary, invoice | 3110.07 | 69.32 | 87.59 |
| Vocabulary, fatura | 4442.31 | 65.80 | 92.03 |

The initial unfiltered vector fills still took 29.29 and 27.14 seconds.
These results apply to warm selective tag queries. They do not imply a
similar speedup for unfiltered queries or a shorter cold fill.

## Worker limits

[Directory samples](job-search/copy.jsonl) use 400 files per run. Small files
contain 4 KiB each. The mixed dataset replaces every twentieth file with a
2 MiB file. Each job checks the destination against the same input manifest
and verifies written data. The foreground loop lists 25 unrelated entries
between job status checks. The sampler counts staging names every 3 ms and
can miss short-lived writes. The configured limit is an upper bound. The
live budget can shrink a group to a single writer.

| Data | Limit | Observed peak | Files/s | Peak MiB | Browse p95 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Small | 1 | 1 | 33.76 | 141.12 | 76.07 |
| Small | 2 | 1 | 19.05 | 155.52 | 70.86 |
| Small | 4 | 4 | 476.76 | 197.63 | 116.44 |
| Mixed | 1 | 1 | 200.70 | 170.25 | 112.71 |
| Mixed | 2 | 2 | 231.35 | 183.61 | 126.26 |
| Mixed | 4 | 4 | 220.99 | 190.80 | 159.67 |

Use two writers per volume on desktop. In the mixed run this met the
150 ms foreground target and had the highest throughput. Four exceeded
the target. Two also left more RSS headroom than four relative to the
[RES-002 baseline](indexing-budget.md) of 208 MiB for the 1k duplicate
deep scan. These are separate workloads. Do not add their peaks together.
The small-file measurements span a change in pressure and cannot establish
a scaling factor. They support keeping the single-writer fallback.
