---
id: DESK-110
title: Keep files of other folders out of the Media view
status: Done
assignee: bernardopg
priority: Medium
milestone: M3
sprint: S11
tags: [explorer, media-view, bug]
related_tasks: [DESK-109]
last_updated: 2026-12-28
---

## Description

Live updates can add files from outside the open folder to the Media view. Seen during DESK-109 with a folder of 45 photos: `server.log`, two folders above, showed up as a tile and the view counted 46 to 48 tiles. The answer of `files.media_listing` had only the 45 photos.

## Implementation Steps

- [x] Write a test that sends an event for a file outside the folder and fails
- [x] Apply the folder and media type of the query to live updates

## Acceptance Criteria

- [x] A new or changed file outside the open folder does not appear
- [x] A new file that is not a photo or video does not appear
- [x] A new photo in the open folder still appears without a reload

## Evidence (2026-12-28)

Merged in #849 at `b74d1d639`. Measured on Linux with a debug `wing-server`, a temporary data directory, folders of 45, 60 and 10 JPEG files, and Chromium driven by Playwright with scrollbars that take room, before and after the change.

| Check | Before | After |
|---|---|---|
| Write to `server.log` two folders above, create a text file there and a photo in the folder beside | 45 tiles become 49, 50 and 53 | 45 |
| Create `notes.txt` in the open folder | 55 | 45 |
| Create a photo in the open folder, then edit it | 57, with 11 that do not belong | 46, as after a reload |

- Five cases in `useNormalizedQuery.filtered.test.ts` and one in `MediaView.test.tsx` fail with the old code.

Limits: the filter ignores the device, so a file at the same path on another device can still show up until the next fetch. The daemon names the current device in every event, so the client cannot tell: [CORE-037](../core/CORE-037-send-each-live-update-to-the-right-listing.md).
