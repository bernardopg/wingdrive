---
id: ADAPT-030
title: "Make source search freshness visible"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: High
milestone: M8
sprint: S19
tags: [adapters, search, core, interface]
depends_on: [ADAPT-026]
related_tasks: [ADAPT-010, ADAPT-012, ADAPT-014]
last_updated: 2026-12-27
whitepaper: Section 6.8
---

## Outcome

Expose prefix behavior, account scope, indexing lag and last successful refresh for imported records.

Prerequisites: [ADAPT-026](../adapters/ADAPT-026-library-search-source-items.md).

## Acceptance test

- [x] Compare two sources sharing a title. Update one while the other fails and verify scope, stale indicator, counts and recovery after restart.

## Engineering notes and existing criteria

## Description

ADAPT-026 made the library search reach source items. Checking it on an isolated instance left
these gaps, none of which blocks the adapter tasks.

## Implementation Steps

- [x] Prefixes find stemmed words while typing: source indexes use the `porter` tokenizer, which stems the prefix too, so `harn` does not find `harness` (stem `har`). Options: a second unstemmed FTS5 table or column for prefix queries, or the `trigram` tokenizer, with a migration that rebuilds existing indexes
- [x] Source hits outside the Library scope: the Explorer starts searches in *This Folder*, where source hits do not show. Offer them there (a "N matches in your sources" link that switches to Library) or start search in Library when the folder has no match
- [x] Results follow syncs: `sources.search` results are cached by query and do not refresh when a sync changes the source, until the query changes. Invalidate them on the source sync job's completion
- [x] Hits ranked across sources on one scale: each source ranks with its own bm25 statistics, so a small source's hits can outrank better matches of a large one
- [x] `sources.get_item` returns `Option<SourceItem>`, but the generated TypeScript type drops the `null` (as for every `Option` query output, such as `files.by_id`); fix the generator so callers see `SourceItem | null`
- [x] The mobile app shows source hits in its search

## Acceptance Criteria

- [x] Typing `harn` finds an item that contains `harness`
- [x] A search started in a folder tells you about matches in your sources
- [x] An item a sync adds shows in a search already on screen

## Evidence (2026-12-26)

Merged in #813 at f8adcf7cf. Checked at b48351958 on Linux (Ubuntu 24.04) with debug builds.

| Item | Proof |
|---|---|
| Two sources share a title, one updates while the other fails, then the core restarts | `cargo test -p wing-core --test source_search_test -- --test-threads=1` |
| `harn` finds `harness`, and indexes of an earlier version are rebuilt, also after an interruption | `cargo test -p wing-archive --test source_search_test` |
| One scale across sources | `hits_of_every_source_are_ranked_on_one_scale` in the same file |
| A folder search tells about source matches, and an item that a sync adds shows on screen | `bun test packages/interface/src/routes/explorer/views/SearchView/SearchView.test.tsx` |
| The generator keeps `null` | `cargo test -p wing-core --lib -- type_extraction` and `bun run typecheck` |
| The phone app lists source hits | `bun test src/__tests__/mobileRoutes.test.tsx` in `apps/mobile` |

Live check with `wing-server` and the Obsidian adapter: moving the vault away made the open search say that the last sync failed, with the time of the last good one. Moving it back cleared the message.

Each source has a second index without stemming (`search_prefix`). The registry has no accounts, so the scope is the source. A source is stale when its last sync failed or none ever finished.

Limits: Windows, macOS, the Tauri window and a phone or emulator were not tested. Search latency, migration time and index size were not measured on a large source. The restart ran in the same process. Source hits do not open on the phone: [MOB-029](../mobile/MOB-029-open-source-hits-on-the-phone.md).

Checked on 2026-12-27 with 3.19.0 with a source of 20,000 notes (31 MB) and in a Tauri window on Linux: a whole word takes 58 ms (95th percentile 85 ms), a prefix of three letters 158 ms (647 ms), and the index takes 161 MB. The import took 15 minutes, and searches during it could fail with `database is locked`: [ADAPT-033](ADAPT-033-import-a-large-source-in-minutes-and-keep-search-fast.md).
