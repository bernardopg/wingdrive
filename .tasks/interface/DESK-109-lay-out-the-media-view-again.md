---
id: DESK-109
title: Lay out the Media view again when the window gets narrow
status: To Do
assignee: bernardopg
priority: Medium
milestone: M3
sprint: S11
tags: [explorer, media-view]
last_updated: 2026-12-25
---

## Description

Open a folder with about 45 photos in the Media view at 1280 x 720, with the sidebar and the Inspector visible. Make the window 720 x 1280. The thumbnails overlap vertically and the gallery stops before the bottom. After opening another folder and coming back at the same width, the grid is correct. Seen in the web client in Chromium with 3.18.0.

## Implementation Steps

- [ ] Write a test that changes the width of the Media view and fails
- [ ] Measure the rows again when the column count or the tile size changes
- [ ] Check the scroll position after the change

## Acceptance Criteria

- [ ] No thumbnails overlap after a change from 1280 to 720 px and back
- [ ] The last row can be reached by scrolling at each width
- [ ] A test covers the change of width
