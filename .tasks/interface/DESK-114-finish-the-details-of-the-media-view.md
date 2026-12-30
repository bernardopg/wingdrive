---
id: DESK-114
title: "Finish the details of the Media view"
status: Done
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

- [x] Take the date format from the language of the interface
- [x] End the gallery above the status bar
- [x] Put a new file at its place in the sort order, or fetch the listing again when the client cannot tell the place

## Acceptance Criteria

- [x] The date header is in Portuguese with the interface in Portuguese
- [x] The last row and the end of the scrollbar are visible, with and without the status bar
- [x] A new photo appears at the same place as after a reload, for each sort order

## Evidence (2026-12-28)

Merged in #852 at `24ef5192c`. Measured in Chromium against a real daemon.

| Check | Before | After |
|---|---|---|
| Date header, language changed while the view is open | "27 - October 1, 2023" in both | "October 1 – 27, 2023", "1 – 27 de outubro de 2023" |
| End of the gallery at 1280x720 and 720x1000 | 23 px of the last row and 24 px of the scrollbar hidden | nothing hidden, with and without the status bar |
| One new photo, sorted by name | 47 of 47 | 12 of 47, its place |
| 300 new photos in 28 s | no fetch, wrong order | 6 fetches, right order after the last file |

A new file shows at once at the end, and the listing is fetched again to put it in its place. The first fetch comes after 250 ms, and the pause doubles up to 5 s while files keep coming. The client does not copy the sort rules of the daemon.

Limits: a listed file that is renamed or edited keeps its place until the next fetch. The order was measured in the Media view and in columns, and not in the folder preview or on the phones.
