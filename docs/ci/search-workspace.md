# Explorer search and collections

## Linux replay, 2026-12-20

The web Explorer and the CLI returned one file for `invoice AND NOT old` in
a disposable library containing invoice.txt, invoice old.txt and ledger report.txt.
Both returned the UUID for invoice.txt. Saving the query as Billing, clearing it
and reopening it restored the original folder. Removing invoice.txt from Reports
left the file in the search results. With a five-entry history, Enter recorded
the query and ArrowDown selected it.

## Repeat the checks

Run these commands from the repository root with a debug CLI and daemon.
The Python replay starts an isolated instance and creates temporary libraries.

```sh
cargo test -p wing-core --test search_test
python3 scripts/tests/search_workspace.py
bun test packages/interface/src/routes/explorer/hooks/searchQuery.test.ts
bun test packages/interface/src/routes/explorer/explorerViews.test.tsx
bun test packages/interface/src/routes/explorer/context.test.tsx
```

The replay compares ordered IDs from the CLI, direct query and background job
for `"ledger report" AND NOT old OR invoice`. It checks cancellation (a small
job can finish first), restart, a move into a subfolder, removal of the
collection and isolation between libraries. The Rust tests exercise stale
writes and page boundaries. The interface tests cover unavailable roots,
conflicting filters and history limits. For larger datasets see
[background search](background-search.md) and [ranking](search-ranking.md).

## Scope and privacy

A library stores saved definitions, history preferences and manual collections
in its own database. Windows use the revision they read when writing. After a
conflict, reload before retrying. This prevents a stale window from silently
restoring cleared history. History starts disabled. Clearing history leaves
explicitly saved searches intact. This check covers the workspace record only.
Shell history, external logs and backups have separate retention policies.

Collections reference entry UUIDs. Removing a collection never issues a file
operation. A missing entry can stay in the collection until you remove it.
The replay covers a rename within one indexed location on Linux. Moving files
between devices can create new entries.

## Local results and limits

On Linux with a debug core, 27 integration tests passed and two optional
benchmark or model tests were ignored. The daemon replay passed, including
ascending name order after restart. The three interface suites passed 63
tests. The web production build warned about chunks larger than 500 kB.

For six panel toggles in 180 animation intervals, the web preview measured
58.4 and 60.0 fps without recording. During capture the browser measured
47.6 fps. The encoded video had 244 frames in 4.16 seconds. sim-fps reported
58.3 fps and 25 drops. These measurements cover different stages of rendering
and capture. They do not establish sustained 60 fps or native desktop performance.
