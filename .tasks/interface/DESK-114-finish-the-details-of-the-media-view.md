---
id: DESK-114
title: "Finish the details of the Media view"
status: To Do
assignee: bernardopg
priority: Low
milestone: M3
sprint: S11
tags: [explorer, media-view, i18n, bug]
related_tasks: [DESK-109, DESK-110, DESK-112]
last_updated: 2026-12-28
---

## Description

Found during #849, present before it:

- The date header is always in US English, also with the interface in Portuguese (`MediaView/utils.ts`).
- The gallery runs under the status bar, which covers a part of the last row and of the scrollbar.
- A new photo stands last until the next fetch, and not where the sort order puts it. Every listing that merges live updates does this (`useNormalizedQuery.ts`).

## Implementation Steps

- [ ] Take the date format from the language of the interface
- [ ] End the gallery above the status bar
- [ ] Put a new file at its place in the sort order, or fetch the listing again when the client cannot tell the place

## Acceptance Criteria

- [ ] The date header is in Portuguese with the interface in Portuguese
- [ ] The last row and the end of the scrollbar are visible, with and without the status bar
- [ ] A new photo appears at the same place as after a reload, for each sort order
