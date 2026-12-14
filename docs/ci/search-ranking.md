# Indexed filename ranking on Linux

On 2026-12-14 we ran the direct file search against a disposable SQLite
library with 1,000 synthetic names. The integration test created real files,
indexed them in shallow mode and searched for `invoice` in that location.
The benchmark uses a debug build and measures the entire query through
result construction. It excludes UI rendering, IPC and indexing.

![Relevance and median latency](../images/search-ranking.svg)

## What changed

One hundred filenames contained `pagamento` and the other 900 contained
`guitar`. Each name also contained `invoice` and a unique four-digit number.
We defined a relevant result as one containing the payment clue. Both modes
returned 1,000 matches. The last Fast page contained one relevant name in
the first ten. Normal returned ten in every run. The baseline depends on
entry order when BM25 scores tie. The fixture tests a known bilingual topic.
It cannot predict precision on a personal library.

Fast ran first, followed by Normal. Each mode had one warm-up and eleven
measured runs. Median latency rose from 7,714 to 10,166 microseconds,
a difference of 2,452 microseconds. [Sorted samples](search-ranking.csv)
record the timings and the last page's relevance count. This measures
the built-in model. Loading optional vectors has a separate cold-start cost.

## Optional model

We exported 21,722 word vectors of 384 dimensions from the local
`Qdrant/all-MiniLM-L6-v2-onnx` snapshot at
`5f1b8cd78bc4fb444dd171e59b18f3a3af89a079` using NumPy 2.4.6,
ONNX Runtime 1.32.0 and tokenizers 0.23.3. The export had SHA-256
`77e81165fcec12ca2247b13734f6b6f6a356e36931048feef92241aa562c0ae3`.
The model and exported vectors stay outside the repository.

For the query `ocean`, the real SQLite test ranked `ocean-sea.txt`
(0.8201) ahead of `ocean-keyboard.txt` (0.0375). The first stage excluded
`sea.txt`. This example checks the optional path for a word outside the
built-in vocabulary. The daemon combines precomputed word vectors at query
time. This test does not exercise sentence inference or a persistent vector
index of library files.

## USB daemon smoke test

On a Seagate BUP Slim NTFS disk, a named Linux daemon instance indexed
1,004 temporary files in shallow mode. We used the same 1,000 invoice names
plus `invoice-hidden.jpg`, `ocean-sea.txt`, `ocean-keyboard.txt` and `sea.txt`.
The daemon started with the optional vocabulary. With a page size of ten,
direct and background CLI queries returned identical ordered file IDs.
The invoice query matched 1,001 names and all ten displayed names contained
`pagamento`. The ocean query returned two names with sea ahead of keyboard.
The test stopped the isolated daemon, removed its library and temporary
directory and unmounted the disk.

## Reproduce

```sh
cargo test -p wing-core --test search_test
cargo test -p wing-core --test search_test benchmark_semantic_search -- --ignored --nocapture
python3 scripts/search-vectors.py /path/to/snapshot /path/to/wing.vec
WINGDRIVE_SEARCH_VECTORS=/path/to/wing.vec cargo test -p wing-core --test search_test local_word_vectors -- --ignored --nocapture
bun test packages/interface/src/routes/explorer/hooks/searchQuery.test.ts
(cd website && bun run build && python3 scripts/check-blog.py)
```

The 23 regular integration tests passed. The two explicit runs above also
passed. The tests cover filtering, totals, facets, stable one-row pages,
score breakdowns, cancellation and background parity.

## Client checks

The isolated React toolbar in Chromium at 768 by 500 switched from ascending
name order to descending relevance and back. The test used a simulated
Explorer context. Its output line displays the request sent by the component.

![Portuguese ranking control](../images/search-ranking-toolbar.png)

The static site build emitted 63 pages. Both language indexes, four pairs of
articles, canonical URLs, language links and RSS passed validation. Chromium
opened the blog and navigated between articles at widths 320, 390, 768, 1101
and 1280. A separate Xvfb capture of the blog and toolbar produced 572 frames
over 9.52 seconds at 60 fps with zero drops according to sim-fps. That result
measures recorder cadence on this host. Packaged Tauri performance and other
operating systems were outside this run.
