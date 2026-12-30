---
id: ADAPT-035
title: "Keep the item list right while a source imports"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: Low
milestone: M8
sprint: S19
tags: [adapters, interface, bug]
related_tasks: [ADAPT-033]
last_updated: 2026-12-30
---

## Description

Found by reading during #861, both in `packages/interface/src/routes/sources/SourceDetail.tsx`:

- The list loads its pages by offset, newest first. Items that arrive during an import move the others down, so the next page repeats items or skips them.
- A source that cannot be loaded shows its error twice.

## Implementation Steps

- [x] Load the next page after the last item that is shown, not after a number of items
- [x] Show the error once, with a way to try again

## Acceptance Criteria

- [x] Scrolling through a list while 1,000 items arrive shows each older item exactly once
- [x] A source that cannot be loaded shows one error, and it goes away when the source loads

## Evidence (2026-12-30)

[PR #874](https://github.com/bernardopg/wingdrive/pull/874) merged as `39497db61`. SourceDetail.test.tsx passed 13 tests and related_records_test passed 11. In Chromium against wing-server, 1,000 new items arrived while the list scrolled. All 450 older items appeared once. The old interface repeated items and mishandled both error states. The desktop and phone apps were outside this test.
