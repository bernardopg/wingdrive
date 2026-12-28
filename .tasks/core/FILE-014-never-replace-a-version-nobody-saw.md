---
id: FILE-014
title: "Never replace a version that nobody saw"
status: To Do
assignee: bernardopg
parent: FILE-000
priority: High
milestone: M3
sprint: S11
tags: [files, copy, network, data-safety]
related_tasks: [FILE-010, FILE-011, FILE-013, SEC-014]
last_updated: 2026-12-27
---

## Description

When two devices replace the same file at the same time, the second one replaces the work of the first without a word. No write checks that the file is still the version that the user saw.

Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md), proposed on 2026-12-27.

## Implementation Steps

- [ ] Send the version that the client saw (size, time and, when known, hash) with each replace, move and delete
- [ ] Compare it at the device that has the disk, set the old file aside instead of overwriting it, and check it again afterwards
- [ ] Keep both files when they differ, with a name that shows the device and the time, and tell both people
- [ ] Show an optional reservation with a name and an end, kept by the device that has the disk

## Acceptance Criteria

- [ ] Two devices replace one file at the same moment: both contents are there, and both users are told
- [ ] A file that another program changes during the replace is kept
- [ ] A delete of a file that somebody changed meanwhile does not delete the change
- [ ] A reservation ends by itself when its device disappears
