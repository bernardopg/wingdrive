---
id: INDEX-016
title: "Merge the duplicate trees of older libraries"
status: To Do
assignee: bernardopg
parent: INDEX-000
priority: Low
milestone: M6
sprint: S10
tags: [indexing, locations, tags, interface]
related_tasks: [INDEX-008]
last_updated: 2026-12-26
---

## Description

INDEX-008 gives each folder one entry, but it merges nothing in a library that already indexed a folder twice. Such a library still lists a file twice in a search, and a tag set on one copy is missing on the other. The workaround is to remove the inner location and add it again. The interface also does not show that a location is inside another one.

## Implementation Steps

- [ ] Merge two trees of one folder on one device, with the tags, metadata and favorites of both
- [ ] Sync the merge as one change that an older peer can apply
- [ ] Show nesting in the list of locations, and say which location decides the rules of a folder

## Acceptance Criteria

- [ ] After the merge each file has one entry, with every tag of both copies
- [ ] An interrupted merge leaves both trees or one, never a part
- [ ] The list of locations shows which one is inside another
