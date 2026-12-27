---
id: DESK-109
title: Lay out the Media view again when the window gets narrow
status: Done
assignee: bernardopg
priority: Medium
milestone: M3
sprint: S11
tags: [explorer, media-view]
last_updated: 2026-12-27
---

## Description

Open a folder with about 45 photos in the Media view at 1280 x 720, with the sidebar and the Inspector visible. Make the window 720 x 1280. The thumbnails overlap vertically and the gallery stops before the bottom. After opening another folder and coming back at the same width, the grid is correct. Seen in the web client in Chromium with 3.18.0.

## Implementation Steps

- [x] Write a test that changes the width of the Media view and fails
- [x] Measure the rows again when the column count or the tile size changes
- [x] Check the scroll position after the change

## Acceptance Criteria

- [x] No thumbnails overlap after a change from 1280 to 720 px and back
- [x] The last row can be reached by scrolling at each width
- [x] A test covers the change of width

## Evidence (2026-12-26)

Merged in #803 at 3ff4822ca. Checked at 3cd8a160c on Linux with a debug `wing-server` on a temporary data directory, 45 JPEG files and Google Chrome driven by Playwright. The script measured the rectangle of each thumbnail with the old and the new code.

The virtualizer kept the row heights when the tile size changed but the column count did not. The rows are now measured again when the tile size changes, and `useKeepTopRow` keeps the same photos at the top.

| Check | Before | After |
|---|---|---|
| Overlapping pairs at 720 x 1280 | 80, up to 69 px | 0 |
| Widths with a wrong row height, 30 widths from 1280 to 720 px in both directions | 21 | 0 |
| Space below the last row at 720 x 1280 | 402 px | 1 px |
| Photo at the top after 1280, 720 and 1280 px, from the middle | 07, 01, 01 | 07, 05 (07 is in the same row), 07 |

- `bun test packages/interface/src/routes/explorer/views/MediaView/MediaView.test.tsx`: 2 pass. Both fail with the old `MediaView.tsx`.
- `bun run typecheck` and the 45 test files of the Explorer passed.

Limits: the Tauri window, Windows, macOS and touch scrolling were not tested. The tiles showed placeholders, because the check generated no thumbnails.

Checked on 2026-12-27 with 3.19.0 in the Tauri window on Linux and Windows 11 at six widths: no tile overlaps. On Windows the view scrolls 10 pixels to the side and shows light scrollbars: [DESK-112](DESK-112-scrollbars-of-the-media-view-on-windows.md). Still open: macOS and touch scrolling.

Found in the same check, present before the change: [DESK-110](DESK-110-keep-other-folders-out-of-the-media-view.md) and [DESK-111](DESK-111-start-a-folder-at-the-top-in-the-media-view.md).
