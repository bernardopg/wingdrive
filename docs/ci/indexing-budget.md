# Indexing cost and filtered search

## How to repeat the measurements

On Linux, build the debug CLI and daemon. Export the [same vocabulary](search-ranking.md#optional-model)
and point `MODEL` at its absolute path. Use a disposable working directory for
results. Each invocation creates a fresh profile and removes it on exit.
The benchmark creates its data under the checkout so it uses the same disk.

```bash
cargo build --bin wing --bin wing-daemon
for run in 1 2 3; do
  for count in 1000 10000; do
    for mode in shallow deep; do
      for data in distinct repeated; do
        for vocab in "" "$MODEL"; do
          python3 scripts/tests/indexing_budget.py "$count" "$mode" "$data" "$vocab" 60 >> /tmp/scans.jsonl
        done
      done
    done
  done
done
for pressure in normal battery memory thermal; do
  WINGDRIVE_BENCH_PRESSURE=$pressure python3 scripts/tests/indexing_budget.py 1000 deep distinct '' 1 interactive
done
for n in 10000 100000; do
  python3 scripts/tests/filtered_recall.py "$n" "$MODEL"
done
```

Measurements use an i7-1255U with 38.8 GiB RAM and NVMe storage on Linux.
Files were freshly written. We did not evict the page cache. Up to five
profiles ran concurrently, with other builds on the host. Compare daemon
CPU and memory within a profile. Wall times include contention and CLI polling.
The optional 384-dimensional vocabulary has SHA-256
`77e81165fcec12ca2247b13734f6b6f6a356e36931048feef92241aa562c0ae3`.

The sampler reads elapsed seconds, RSS in KiB, CPU seconds, physical bytes read
and logical bytes read from the daemon's procfs counters. Subtract adjacent
samples for increments except RSS, which is a point measurement. A logical read
can hit page cache. The first empty semantic query loads the vocabulary before
the scan. The first populated query fills vectors and the next one reads them.
Job log timestamps map to the nearest 100 ms sample. Short phases can share a
sample. The idle window starts after the warm lookup. Background services and
the allocator can retain memory during that window.

## Duplicate files

One in ten files contains payment words and the rest contain a music term.
The distinct variant appends a unique six-digit number. The repeated variant
appends the same six digits to every file. Both variants use opaque names.

In the original daemon the 1,000-file repeated deep scan without a vocabulary
took 368.34 seconds. RSS rose from 160,356 KiB to 1,227,852 KiB before vector
fill and stayed at 1,339,028 KiB after idle. Distinct data took 12.06 seconds
and settled at 225,696 KiB. The distinct run also issued interactive searches.
These controls locate the growth before vector fill. They do not assign all
resident pages to a particular allocator or service.

The file event constructor resolves each alternate path for each duplicate.
The content phase now estimates that expansion from local entry counts.
Above 1,024 path references per batch it sends FilesModified with the paths
instead. Explorer refetches listings. The index, sync records and full file
details remain available. A consumer listening exclusively for individual
file resources should subscribe to FilesModified as well.

## Scheduling

Index and copy jobs sample pressure at startup and at safe batch boundaries,
at most every two seconds. Discovery starts with one worker under pressure.
The processing phase starts with batches of 250 instead of 1,000 and hashing
uses up to 25 files instead of 100. Copy jobs yield between sources and groups of directory entries. A single
large transfer can run without a boundary. Sleeping never holds the processing
transaction. Each sleep checks cancellation every 100 ms.

| Signal | Enter | Recover | Sleep per second of work |
| --- | --- | --- | --- |
| Persistent search | 150 ms | Five seconds without a slow query | 1 s |
| Battery | Discharging | External power | 15 s, or 23 s during foreground activity |
| Memory | Less than 1,024 MiB available | At least 2,048 MiB | 3 s |
| Temperature | Within 5 °C of sensor critical limit | More than 12 °C below limit | 3 s |

The largest delay wins. While discharging, only power status needs polling. Directory listings, location listings and persistent search requests signal
activity for five seconds. Work time is capped at five seconds per boundary.
No single delay exceeds 20 seconds. A battery wait checks for external
power at least every two seconds between scheduler wakeups.
These are initial budgets. They do not enforce a process memory ceiling.
Power detection covers Linux system batteries, Windows AC status and macOS
power source. Thermal monitoring requires a sensor with a reported critical
temperature. Debug builds accept the pressure override above to reproduce
scheduling without heating the machine or draining the battery.

## Filtered recall

The synthetic benchmark creates a real local location and a tag, then populates
only its disposable database. This isolates retrieval from disk indexing.
The first N minus 20 entries contain both query words. The final 20 have the
tag. Ten contain payment terms in English or Portuguese and ten contain music
terms. An exhaustive SQL join supplies the relevant IDs independently of the
ranker. The document names contain no query tokens. Fast name search is the
negative control. The semantic queries are `invoice` and `fatura`.

A query against a missing location isolates startup from the first full fill.
The benchmark restarts the daemon with a vocabulary and verifies replacement
of the model identifier on every stored row. It measures 11 warm requests per
query and reports nearest-rank p50 and p95 (the maximum here), including CLI
startup and RPC. Peak RSS uses VmHWM. Both precision and recall divide by ten
because each page has ten slots and each query has ten relevant documents.

## Measurements on 2026-12-20

The following traces and replays predate the revised battery policy. See [the follow-up measurements](job-search-replay.md) for the new policy.

The [48 traces](indexing-phases.jsonl) use the notification limit before
adaptive pacing. Each line contains phase counters, a 100 ms sampled peak
and elapsed seconds paired with RSS every five seconds. Each table cell
is the median of three runs. Scan time excludes startup and vector fill.

| Files | Mode | Data | Vocabulary | Scan s | Peak MiB | Idle MiB |
| ---: | --- | --- | --- | ---: | ---: | ---: |
| 1000 | shallow | unique | no | 2.8 | 204.5 | 204.4 |
| 1000 | shallow | unique | yes | 2.2 | 251.5 | 236.8 |
| 1000 | shallow | repeat | no | 4.8 | 221.8 | 221.8 |
| 1000 | shallow | repeat | yes | 2.2 | 261.6 | 246.3 |
| 1000 | deep | unique | no | 15.5 | 212.7 | 210.5 |
| 1000 | deep | unique | yes | 14.3 | 242.3 | 240.5 |
| 1000 | deep | repeat | no | 12.7 | 208.0 | 207.7 |
| 1000 | deep | repeat | yes | 12.6 | 262.4 | 249.1 |
| 10000 | shallow | unique | no | 21.0 | 332.9 | 328.4 |
| 10000 | shallow | unique | yes | 29.2 | 367.8 | 362.2 |
| 10000 | shallow | repeat | no | 40.5 | 344.2 | 344.2 |
| 10000 | shallow | repeat | yes | 21.0 | 373.8 | 365.2 |
| 10000 | deep | unique | no | 121.4 | 336.3 | 333.1 |
| 10000 | deep | unique | yes | 119.6 | 381.7 | 372.1 |
| 10000 | deep | repeat | no | 85.5 | 315.0 | 304.8 |
| 10000 | deep | repeat | yes | 95.2 | 359.6 | 350.0 |

![Resident memory over time for four deep scans](indexing-rss.svg)

## Interactive replay

All [interactive replays](indexing-replays.jsonl) finished. Each row is one replay with distinct files, no
vocabulary, and concurrent CLI searches. The baseline uses the notification
limit alone. Normal uses live sensors. The other rows inject one signal in
the debug daemon while retaining live pressure signals. CPU measures daemon
CPU seconds divided by elapsed scan seconds, with 100% equal to one core.
Search p95 includes CLI startup. The runs shared the host with other work.

| Files and mode | Policy | Seconds | CPU % | Peak MiB | Files/s | Search p95 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 1k deep | Baseline | 12.9 | 93.22 | 212 | 77.68 | 92.96 |
| 1k deep | Normal | 5.6 | 113.08 | 196 | 178.64 | 32.87 |
| 1k deep | Battery | 28.6 | 29.72 | 167 | 35.01 | 48.46 |
| 1k deep | Thermal | 48.3 | 31.74 | 169 | 20.69 | 157.42 |
| 10k shallow | Baseline | 14.2 | 112.25 | 349 | 705.52 | 37.57 |
| 10k shallow | Normal | 161.5 | 28.58 | 256 | 61.91 | 107.45 |
| 10k shallow | Memory | 94.4 | 34.10 | 253 | 105.90 | 124.90 |

Two further 10k runs measured 273 MiB and 55.40 ms p95 at 126.72 files/s
with live sensors, then 266 MiB and 49.46 ms at 169.83 files/s under
simulated memory pressure. The spread between repeats shows how strongly
host conditions affect the results.

Average CPU on simulated battery fell 74% against the adjacent normal run.
A second pair under contention fell from 42.22% to 24.92% (41%). The target
of halving CPU is workload dependent. These runs measure CPU rate, not energy
use. Low memory saved 96 MiB of peak RSS against baseline at the cost of
throughput. Interactive p95 increased. Live thermal pressure can slow even
normal runs. The test does not establish a latency improvement or physical
battery life.

## Tag results

The [32 measurements](filtered-recall.jsonl) contain per-query timing in
milliseconds, peak KiB, missed IDs and both metrics at ten. With tag filtering
after truncation (pre), both semantic models missed all ten relevant files
in both languages at both sizes. Applying the tag constraint first (post)
gave precision and recall of 1.0 for all eight semantic cases. Name search
returned no relevant results as expected. The test verified that switching
models replaced the previous model on all rows.

Scanning 100k entries remains expensive. Initial fill took 30.39 s for
topics and 48.08 s with the vocabulary in the post runs. Warm semantic p95
ranged from 1.85 to 4.44 s. Tags now constrain scoring before truncation,
but scanning still visits the full scope. Other filters such as size and
date still operate on the top 5,000 candidates. These synthetic results
measure the effect of late tags, not general language quality.
