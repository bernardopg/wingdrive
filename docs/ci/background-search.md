# Background file search on Linux

On 2026-12-13 we indexed 1,100,000 generated files with a debug build of
WingDrive. The local daemon used a disposable home and a single library on
NVMe. Shallow indexing covered 1,000 folders on NVMe and 100 folders on a
Seagate USB hard drive mounted as NTFS. Each folder held 999 invoice files
and one ledger file, each with eight bytes. Including directories and roots,
the database held 1,001,001 and 100,101 entries respectively.

## Measurements

![Time to first page and complete page in milliseconds](../images/background-search.svg)

Median times in milliseconds over five runs per scope.

| Scope | Receipt | First page | Complete | Direct |
| --- | ---: | ---: | ---: | ---: |
| NVMe | 4.71 | 18.29 | 406.55 | 399.63 |
| USB | 4.47 | 14.56 | 64.69 | 64.05 |
| Library | 4.56 | 15.75 | 217.49 | 257.58 |

All five cancellations reached Cancelled. Median confirmation took 12.78 ms.

[Raw samples](background-search-results.json) include the earlier run during
local compilation. Two library searches in that run took over six seconds to
return the first page. The daemon also reported lock contention while updating
content statistics. Load and cache state varied between runs. These samples
cannot isolate the effect of each change or establish a latency guarantee.

Each duration starts before the first TCP request on localhost. The first
page can be a prefix preview or the final page. Completion includes the
substring scan and ranking. Direct search returns one page. Both paths use
the same optimized SQL. Scope selects entries in the local index. These
measurements do not represent raw USB or NVMe throughput.

## Reproduce

Use an isolated daemon with two shallow locations. Create folders named
`folder0000` through `folder0999` on NVMe and through `folder0099` on USB.
Use names such as `ledger-usb-0000-0000.txt` and `invoice-usb-0000-0001.txt`,
substituting the volume, folder and file numbers. Wait for indexing to finish.
Run the [benchmark](../../scripts/tests/background_search_bench.py) with
the TCP port and three UUIDs.

```sh
python3 scripts/tests/background_search_bench.py "$PORT" "$LIBRARY" "$NVME" "$USB"
```

The script alternates the order of direct and background calls over five
pairs per scope. It searches for ledger in Normal mode with the txt filter,
sorted by descending relevance. Across 15 pairs the first 50 IDs in order,
totals and facets agreed. The three scopes returned 1,000, 100 and 1,100
matches. Cancellation measures the time from sending cancel to reading
Cancelled for a query without matches. SQLite can still finish a statement
already in flight.

## Database checks

- During indexing, a read transaction compared two plans for the same
  location. Starting with the closure table took 11,762.41 ms. Starting with
  FTS5 took 2.88 ms. All 100 ordered IDs and scores agreed. This was one
  statement on a partially indexed library.
- On the full index the read-only count expressions took about 2,596 ms
  with a correlated scan per kind and 102 ms with one grouped scan. All 25
  counts agreed. Shallow indexing left them at zero. The regression test
  in [library_manager_test.rs](../../core/tests/library_manager_test.rs)
  covers repeated file identities, directories and a stale count.

## Client checks

The CLI returned both IDs and retrieved a five-row page with 1,100 matches.
A second library could neither read nor cancel the first library's search.
The original query completed and was unavailable after 125 seconds.

![Explorer in Portuguese during search and after completion](../images/background-search-explorer.png)

The Chromium test mounted the real toolbar, Explorer query hook and client
with a test provider and a ten-row list connected to the daemon. Replacing
a query cancelled the first job. The second produced a preview and completed.
The 2.52 second recording contained 152 frames at 60 fps with zero dropped
frames reported by sim-fps. This covers the component in Xvfb. Packaged
Tauri, Windows and mobile rendering were outside this run.

See the [client lifecycle](../core/background-search.mdx) for retention,
progress, cancellation and the limits of this search mode.
