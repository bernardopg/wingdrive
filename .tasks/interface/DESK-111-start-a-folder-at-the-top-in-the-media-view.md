---
id: DESK-111
title: Start a folder at the top in the Media view
status: To Do
assignee: bernardopg
priority: Low
milestone: M3
sprint: S11
tags: [explorer, media-view, bug]
related_tasks: [DESK-109]
last_updated: 2026-12-26
---

## Description

Scroll the Media view and open another folder. The new folder starts at the scroll offset of the previous one. Seen during DESK-109, with the code before and after it.

## Implementation Steps

- [ ] Write a test that opens a second folder after scrolling and fails
- [ ] Reset the position for a new folder, and restore it when going back

## Acceptance Criteria

- [ ] A folder opened for the first time starts at the top
- [ ] Going back restores the position of the previous folder
- [ ] A change of width still keeps the same photos at the top (DESK-109)
