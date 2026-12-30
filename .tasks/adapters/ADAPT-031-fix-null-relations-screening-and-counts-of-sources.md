---
id: ADAPT-031
title: "Fix null relations, screening and counts of sources"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: Medium
milestone: M8
sprint: S19
tags: [adapters, archive, security, bug]
related_tasks: [ADAPT-028, ADAPT-032]
last_updated: 2026-12-30
---

## Description

Found by ADAPT-028 and confirmed in the code (`crates/archive/src/db.rs` and `engine.rs`):

- A `belongs_to` field that is `null` refuses the whole record, and a `null` in a self-referential field keeps the old parent. An adapter cannot detach a record from its parent, and one that prints `null` for the first message of a thread loses that message.
- The safety screening reads only the primary model. Comments and messages are never screened, and since ADAPT-028 the app shows them.
- `sources.list_items`, `sources.get_item` and `sources.related` return quarantined items without a mark.
- The item count of a source adds the records of every model, so a source can say 219 items above a list of 151.

## Implementation Steps

- [x] Accept `null` as no parent, in both kinds of relation, and document it in the adapter contract
- [x] Screen the text of every model that the app can open
- [x] Mark quarantined items in the three queries and in the interface
- [x] Count the primary model, and name the other models apart if they are shown

## Acceptance Criteria

- [x] A record with a `null` parent is stored, and an update to `null` removes the old parent
- [x] A comment with an injected instruction gets the same verdict as an issue with it
- [x] A quarantined item is marked wherever its title or text shows
- [x] The count above a list equals the length of the list

## Evidence (2026-12-30)

[PR #861](https://github.com/bernardopg/wingdrive/pull/861) merged as `26969dcfe`. The related_records_test and source_screening_test suites cover null parents, updates, counts and screening of related records. The RPC and SourceDetail tests and a browser against an isolated server checked the warnings in both languages. The tests supplied a screener. ADAPT-034 tracks the missing production classifier.
