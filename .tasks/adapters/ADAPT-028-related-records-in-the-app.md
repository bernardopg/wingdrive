---
id: ADAPT-028
title: "Navigate related source records"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: Medium
milestone: M8
sprint: S19
tags: [adapters, interface, archive]
depends_on: [ADAPT-004, ADAPT-005, ADAPT-030]
related_tasks: [ADAPT-010, ADAPT-012, ADAPT-014, ADAPT-031, ADAPT-032]
last_updated: 2026-12-27
whitepaper: Section 6.8
---

## Outcome

Define relation labels, direction and scope. Preserve the current query and selection when returning.

Prerequisites: [ADAPT-004](../adapters/ADAPT-004-store-backend.md), [ADAPT-005](../adapters/ADAPT-005-store-ui.md), [ADAPT-030](../adapters/ADAPT-030-source-search-follow-ups.md).

## Acceptance test

- [x] Use a cyclic thread, deleted parent and inaccessible source. Bound traversal and prevent unauthorized previews.

## Engineering notes and existing criteria

## Description

Adapters already write relations: Obsidian links notes to notes, GitHub 1.1.0 writes comments that
belong to their issue, and coding-sessions 0.2.0 links sessions to `tool` and `file` records. The
app lists and searches only the primary model, so none of these show anywhere. Until they do,
coding-sessions keeps each message inside the session body instead of writing message records,
which would store the text twice (87,458 messages, 67 MB on the author's laptop) for nothing the
user can see.

## Implementation Steps

- [x] A library query that returns the records related to one item: `belongs_to` children, the parent, and `many_to_many` links, with each model's title field
- [x] Sources > source > item shows them in sections named after the model (comments, linked notes, tools, files), each one opening its record
- [x] Every new UI text through i18n (`en` and `pt`)
- Moved to [ADAPT-032](ADAPT-032-write-coding-session-messages-as-records.md): coding-sessions `message` records (`belongs_to = ["session"]`, role, position, time, text), written as appended lines arrive, deleted with their session

## Acceptance Criteria

- [x] On an isolated daemon, a GitHub issue shows its comments, an Obsidian note its links and a coding session its tools and files
- [x] A record without relations shows no empty sections

## Evidence (2026-12-26)

Merged in #827 at 8b7feed. Checked on Linux (Ubuntu 24.04): the queries and the interface at 78e2b29, the deletion of a source at 253331539.

`sources.related` returns the parent, the children and the links of one record in both directions, in groups with a label, a count and a cursor. The open item shows the groups that have records, and going back restores the search, the scroll position and the item.

| Item | Proof |
|---|---|
| Cyclic thread and deleted parent | `cargo test -p wing-core --test source_related_test -- --test-threads=1`, `a_cyclic_thread_and_a_deleted_parent_are_plain_answers` |
| Inaccessible source: no title, text or count | `a_source_the_caller_cannot_read_gives_nothing_away` in the same suite |
| Bounded traversal | `cargo test -p wing-archive --test related_records_test` with 100,000 children. 10 records per group, 200 per answer |
| GitHub comments, Obsidian links, tools and files of a coding session | The official adapters on their own fixtures, through the core of an isolated profile. The issue "Crash on start" lists 2 comments, the notes "Trip" and "Budget" show the link from both sides, and sessions list tools and files. Real accounts were not used |
| No empty sections, and the way back | `bun test packages/interface/src/routes/sources/SourceDetail.test.tsx`, and the web client in Chromium in both languages |

Two older defects were fixed on the way. A client could read a source of another library with a path in the source ID, and `sources.delete` removed any folder that such an ID named, before it looked the ID up. An ID is now a plain name that the registry knows (`cargo test -p wing-archive --test delete_source_test`).

Limits: Windows, macOS, a Tauri window and phones were not run. Defects found and not fixed are in [ADAPT-031](ADAPT-031-fix-null-relations-screening-and-counts-of-sources.md).

Checked on 2026-12-27 with 3.19.0: the related records show in a Tauri window on Linux, with an installed adapter. Still open: Windows, macOS and phones.
