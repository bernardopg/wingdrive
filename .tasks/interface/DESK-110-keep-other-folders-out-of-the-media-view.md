---
id: DESK-110
title: Keep files of other folders out of the Media view
status: To Do
assignee: bernardopg
priority: Medium
milestone: M3
sprint: S11
tags: [explorer, media-view, bug]
related_tasks: [DESK-109]
last_updated: 2026-12-26
---

## Description

Live updates can add files from outside the open folder to the Media view. Seen during DESK-109 with a folder of 45 photos: `server.log`, two folders above, showed up as a tile and the view counted 46 to 48 tiles. The answer of `files.media_listing` had only the 45 photos.

## Implementation Steps

- [ ] Write a test that sends an event for a file outside the folder and fails
- [ ] Apply the folder and media type of the query to live updates

## Acceptance Criteria

- [ ] A new or changed file outside the open folder does not appear
- [ ] A new file that is not a photo or video does not appear
- [ ] A new photo in the open folder still appears without a reload
