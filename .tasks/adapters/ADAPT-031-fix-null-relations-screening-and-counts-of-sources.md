---
id: ADAPT-031
title: "Fix null relations, screening and counts of sources"
status: To Do
assignee: bernardopg
parent: ADAPT-000
priority: Medium
milestone: M8
sprint: S19
tags: [adapters, archive, security, bug]
related_tasks: [ADAPT-028, ADAPT-032]
last_updated: 2026-12-26
---

## Description

Found by ADAPT-028 and confirmed in the code (`crates/archive/src/db.rs` and `engine.rs`):

- A `belongs_to` field that is `null` refuses the whole record, and a `null` in a self-referential field keeps the old parent. An adapter cannot detach a record from its parent, and one that prints `null` for the first message of a thread loses that message.
- The safety screening reads only the primary model. Comments and messages are never screened, and since ADAPT-028 the app shows them.
- `sources.list_items`, `sources.get_item` and `sources.related` return quarantined items without a mark.
- The item count of a source adds the records of every model, so a source can say 219 items above a list of 151.

## Implementation Steps

- [ ] Accept `null` as no parent, in both kinds of relation, and document it in the adapter contract
- [ ] Screen the text of every model that the app can open
- [ ] Mark quarantined items in the three queries and in the interface
- [ ] Count the primary model, and name the other models apart if they are shown

## Acceptance Criteria

- [ ] A record with a `null` parent is stored, and an update to `null` removes the old parent
- [ ] A comment with an injected instruction gets the same verdict as an issue with it
- [ ] A quarantined item is marked wherever its title or text shows
- [ ] The count above a list equals the length of the list
