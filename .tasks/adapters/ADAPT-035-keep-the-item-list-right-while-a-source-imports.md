---
id: ADAPT-035
title: "Keep the item list right while a source imports"
status: To Do
assignee: bernardopg
parent: ADAPT-000
priority: Low
milestone: M8
sprint: S19
tags: [adapters, interface, bug]
related_tasks: [ADAPT-033]
last_updated: 2026-12-28
---

## Description

Found by reading during #861, both in `packages/interface/src/routes/sources/SourceDetail.tsx`:

- The list loads its pages by offset, newest first. Items that arrive during an import move the others down, so the next page repeats items or skips them.
- A source that cannot be loaded shows its error twice.

## Implementation Steps

- [ ] Load the next page after the last item that is shown, not after a number of items
- [ ] Show the error once, with a way to try again

## Acceptance Criteria

- [ ] Scrolling through a list while 1,000 items arrive shows each older item exactly once
- [ ] A source that cannot be loaded shows one error, and it goes away when the source loads
