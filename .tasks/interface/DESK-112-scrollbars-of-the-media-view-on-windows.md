---
id: DESK-112
title: "Fix the scrollbars of the Media view on Windows"
status: To Do
assignee: bernardopg
priority: Low
milestone: M3
sprint: S11
tags: [explorer, media-view, windows, bug]
related_tasks: [DESK-109]
last_updated: 2026-12-28
---

## Description

Found on 2026-12-27 on Windows 11 with 3.19.0, where scrollbars take 10 pixels. The Media view scrolls sideways by those 10 pixels (content 773, view 763), and the scrollbars are white in WingDrive Dark because the page keeps `color-scheme: normal`. The rows do not overlap at any of the six widths of DESK-109.

## Implementation Steps

- [x] Subtract the vertical scrollbar from the width of the rows
- [x] Set `color-scheme` from the theme

## Acceptance Criteria

- [ ] The Media view has no horizontal scrollbar on Windows
- [x] Scrollbars follow the light and dark themes

## Evidence (2026-12-28)

Merged in #849 at `b74d1d639`. Measured on Linux with a debug `wing-server`, a temporary data directory, folders of 45, 60 and 10 JPEG files, and Chromium driven by Playwright with scrollbars that take room, before and after the change.

| Check | Before | After |
|---|---|---|
| Content and view at 1280, 1000 and 720 px | 773/763, 773/763, 495/483 | 763/763, 763/763, 483/483 |
| `color-scheme` with dark, light, nord and three custom themes | `normal` | `dark` or `light`, as the background |

The numbers before the change are the ones from Windows. Still open: a look at the app on Windows itself, with the release after 3.20.0.
