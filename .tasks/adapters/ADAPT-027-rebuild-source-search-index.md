---
id: ADAPT-027
title: "Rebuild a source's search index when an adapter update adds search fields"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: Medium
milestone: M5
sprint: S06
tags: [adapters, archive, search]
depends_on: [ADAPT-004]
related_tasks: [ADAPT-012, ADAPT-026]
last_updated: 2026-12-04
---

## Description

When an adapter update adds a field to `[search] search_fields`, `SourceManager::open_with_migration`
(`crates/archive/src/source.rs`) adds the column but skips the `AddFtsColumn` action: the
`search_index` FTS5 table and its triggers keep the old columns, so the new field is stored and
never searched. Found 2026-11-28 with GitHub 1.1.0, which adds `comments` to its search fields: a
source created with 1.0.x keeps comments out of its search until the user adds the source again.

## Implementation Steps

- [x] On `AddFtsColumn`, drop and recreate `search_index` and its triggers from the current schema, then fill it from the primary table (`SourceDb::rebuild_search_index`: a full reinsert of the records screened safe or flagged; FTS5's `'rebuild'` would also index quarantined ones)
- [x] Run it inside the sync's migration, once, and log how many rows were indexed (`open_with_migration`, after `ensure_system_columns`)
- [x] Test: a source created with the old schema finds a record by the new field after the migration (`crates/archive/tests/search_migration_test.rs`, 3 tests, in `scripts/ci-rust.sh`)

## Acceptance Criteria

- [x] A GitHub source created with 1.0.4 finds an issue by a word that only appears in its comments after updating to 1.1.0 and syncing once (checked with 1.2.0, which carries the same field; evidence below)
- [x] A migration that adds no search field leaves the index untouched (`an_update_without_new_search_fields_leaves_the_index_alone`)

## Evidence (2026-12-04)

- Without the rebuild, `an_update_that_adds_a_search_field_makes_it_searchable` fails with
  "comments are not in the search index"; with it, the three tests pass.
- Found on the way: `wing sources reload-adapter` (`adapters.update`) refused every call with a
  pointer to the store, so an adapter under `WINGDRIVE_DEV_ADAPTERS` could not be reloaded. It now
  re-reads the installed and development folders and reports the old and new version and whether
  the schema changed; `library_ops_rpc_test` covers it.
- Real data, isolated debug daemon, account `bernardopg` with the `gh` token: a source created with
  GitHub 1.0.4 synced 4,196 items in 129 s (44 requests); `d5e15bad4`, `11ed2b398` and other words
  from comments found nothing. `wing sources reload-adapter github` reported "1.0.4 -> 1.2.0, data
  schema changed". The next sync ran the migration: `search_index` gained `comments` and holds every
  screened item; 813 s, 1,596 requests, 1,157 comment records (210 review comments) on 589 items in
  its 10 minute comment budget, 2,893 issues left for later syncs. `wing sources search
  grasshopper` then found "ci(deps): bump actions/checkout from 4 to 6", last updated 2026-06-02,
  by a review comment on `.github/workflows/ci.yml:24`.

