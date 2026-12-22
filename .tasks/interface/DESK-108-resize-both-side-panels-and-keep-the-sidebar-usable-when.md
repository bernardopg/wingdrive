---
id: DESK-108
title: "Resize both side panels and keep the sidebar usable when narrow"
status: To Do
assignee: bernardopg
parent: DESK-000
priority: Medium
milestone: M3
sprint: S08
tags: [desktop, web, layout, responsive, ux]
last_updated: 2026-12-22
whitepaper: Section 6.4
---

## Outcome

The user drags the edge of the left sidebar and of the right Inspector, as in the built-in terminal. The buttons at the bottom of the sidebar stay legible at every width.

## Acceptance test

- [ ] Drag, double-click to reset and use the arrow keys on both edges in Tauri and in the browser. The widths survive a restart.
- [ ] At 1920, 1280, 1024 and 800 px, with one and two panes, the content keeps its minimum width and no control overlaps or is cut, in both languages.
- [ ] All bottom actions are reachable at the minimum sidebar width, by pointer, keyboard and screen reader.
- [ ] Dragging holds the display's frame rate with a folder of 5,000 items open, or the measured rate is recorded with the cause.

## Current state

PR #776 adds draggable panels, width limits and an overflow menu for the lower sidebar. Tests cover keyboard
resizing, the stored widths and access to the toolbar. Keep native window and frame timing checks separate.

## Technical design

- Save the preferred width and compute the drawn width from the space available, so a small window does not overwrite it.
- Each pane of the split view measures itself.
- Expose the edge as a `separator` with its value, minimum and maximum. Do not animate while dragging.
- Group the secondary bottom actions in a menu below a measured width, not below a window breakpoint.

## Implementation steps

- [ ] Land the panel store, the resizer and the layout hook with unit tests of the limits
- [x] Rework the sidebar bottom row for narrow and wide states
- [ ] Check macOS title bar controls and the Tauri overlay titlebar at the minimum width
- [ ] Capture both hosts at the four widths, in light and dark themes

## Limits

Not part of the Wingdrop exit condition. It runs beside it because the owner asked for it together.
