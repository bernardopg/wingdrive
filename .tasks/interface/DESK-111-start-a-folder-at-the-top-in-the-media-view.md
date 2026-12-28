---
id: DESK-111
title: Start a folder at the top in the Media view
status: Done
assignee: bernardopg
priority: Low
milestone: M3
sprint: S11
tags: [explorer, media-view, bug]
related_tasks: [DESK-109]
last_updated: 2026-12-28
---

## Description

Scroll the Media view and open another folder. The new folder starts at the scroll offset of the previous one. Seen during DESK-109, with the code before and after it.

## Implementation Steps

- [x] Write a test that opens a second folder after scrolling and fails
- [x] Reset the position for a new folder, and restore it when going back

## Acceptance Criteria

- [x] A folder opened for the first time starts at the top
- [x] Going back restores the position of the previous folder
- [x] A change of width still keeps the same photos at the top (DESK-109)

## Evidence (2026-12-28)

Merged in #849 at `b74d1d639`. Measured on Linux with a debug `wing-server`, a temporary data directory, folders of 45, 60 and 10 JPEG files, and Chromium driven by Playwright with scrollbars that take room, before and after the change.

| Check | Before | After |
|---|---|---|
| Scroll to 400, open another folder | 400 | 0 |
| Scroll that one to 250 and go back | 250 | 400, and Forward gives 250 |
| Second folder at 600, width 1280, 720 and 1280 px | same photo at the top | same photo at the top, no overlap |

- Three cases in `MediaView.test.tsx` and one in `context.test.tsx` fail with the old code. The grid and the list had the same defect and use the same hook.
- The position is also stored 0.4 seconds after the scroll rests, so a restart finds it.

Limits: the Tauri window, macOS and touch scrolling were not tested.
