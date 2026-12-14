# Persistent vector search on Linux

On 2026-12-14 we tested the debug daemon and CLI on Linux. Each run created
a new local library on NVMe. We placed the source files on NVMe first and
then on a Seagate BUP Slim USB hard disk mounted as NTFS through FUSE.
The script creates temporary directories and removes them on exit.

## Reproduce

Build the daemon and CLI. Follow the [model export instructions](../core/background-search.mdx#optional-local-vectors)
using the [same snapshot and checksum](search-ranking.md#optional-model).
Set the variable to the absolute path of the exported vocabulary. The daemon
loads the model once before the timed queries. Without it the repository
uses term fingerprints and built-in topics.

```bash
cargo build --bin wing --bin wing-daemon
export WINGDRIVE_SEARCH_VECTORS=/path/to/minilm.vec
python3 scripts/tests/vector_search_bench.py /path/on/nvme /path/on/usb
cargo test -p wing-core --test search_test local_word_vectors_rank_an_unlisted_topic -- --ignored
unset WINGDRIVE_SEARCH_VECTORS
cargo test -p wing-core --test search_test repository_
python3 scripts/tests/library_encryption_smoke.py
```

## Workload

Each directory holds 1,000 files named opaque-000000.txt through
opaque-000999.txt. Every tenth file contains “pagamento boleto” and the
other 900 contain “guitar”. No filename contains “invoice”. We timed deep
indexing from location registration through the first observation of a
completed scan. The client polls at 200 ms intervals. Then we timed each
CLI process through JSON decoding, including IPC and result construction.
The first semantic query populates the repository. Eleven repeats scan the
stored vectors. We did not evict OS caches. Other work, including Rust
compilation, ran on the machine. These samples cannot establish a hardware
speed advantage or predict performance on a large collection.

## Results

![First query and median repeat time](../../website/public/img/vector-search-en.svg)

| Source | Deep scan | Files/s | First semantic query | Median repeat | Daemon RSS in KiB, before / loaded / after |
|---|---:|---:|---:|---:|---:|
| NVMe | 131.529 s | 7.60 | 310.30 ms | 36.23 ms | 162100 / 196336 / 1755324 |
| USB HDD | 127.903 s | 7.82 | 387.58 ms | 40.95 ms | 152168 / 186756 / 1629904 |

[Raw samples](vector-search-results.json) include the rounded integer rates
reported by the script. The table divides 1,000 by each measured scan time.
RSS comes from Linux VmRSS before loading the vocabulary, after a query on
an empty library, and after indexing and searching. The last number includes
the entire daemon. It warrants separate profiling of deep indexing. It cannot
be attributed to the vector cache alone. Both libraries stored 425,800 bytes
of embedding payload in 1,000 rows, excluding model keys, SQLite pages and
indexes. The vocabulary is shared in memory within each daemon.

Normal returned zero results. Semantic returned 100 in each location, with
10 relevant hits in the first 10. The direct and background page IDs matched.
The payment topic is built in. This controlled test measures a known relation,
not the model's general accuracy. A separate integration test uses the real
21,722-word MiniLM export to retrieve sea.txt for ocean without a literal match.

After a daemon restart each library returned 100 matches. Changing one relevant
file to guitar content, deleting another, renaming a third and adding a payment
file left 99. We checked the new names and absence of the three old ones.
The integration suite also rejects any insert on a warm query and checks
invalidation on an index mode downgrade. A separate password test ran the
same nonliteral lookup in a protected library before and after reopening it.
Ordinary SQLite could not read its databases.

## Independent membership check

We repeated the experiment with new temporary libraries and compared the entire
set of names against the fixture before and after the four changes. Both disks
matched all 100 original and 99 updated names. The raw file keeps this second run
under `exact_membership_check`. The chart uses only the first run.

We also built the Tauri frontend and exercised the real Explorer toolbar in
Chromium with a test context. The Portuguese button selected descending relevance
and clearing it restored name sorting. We checked the static articles in both
languages at widths of 320, 390, 768, 1,101 and 1,280 CSS pixels. The Xvfb
recording of the blog and toolbar contained 632 frames over 10.52 seconds.
The capture reported 60 fps and zero dropped frames. The recording covers
the component and static site, not a native Tauri end-to-end session.
