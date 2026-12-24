---
id: DESK-108
title: "Resize both side panels and keep the sidebar usable when narrow"
status: Done
assignee: bernardopg
parent: DESK-000
priority: Medium
milestone: M3
sprint: S08
tags: [desktop, web, layout, responsive, ux]
last_updated: 2026-12-24
whitepaper: Section 6.4
---

## Outcome

The user drags the edge of the left sidebar and of the right Inspector, as in the built-in terminal. The buttons at the bottom of the sidebar stay legible at every width.

## Acceptance test

- [x] Drag, double-click to reset and use the arrow keys on both edges in Tauri and in the browser. The widths survive a restart.
- [x] At 1920, 1280, 1024 and 800 px, with one and two panes, the content keeps its minimum width and no control overlaps or is cut, in both languages.
- [x] All bottom actions are reachable at the minimum sidebar width, by pointer, keyboard and screen reader.
- [x] Dragging holds the display's frame rate with a folder of 5,000 items open, or the measured rate is recorded with the cause.

## Current state

PR #776 added the draggable panels, the width limits and the overflow menu for the lower sidebar. This task
checked them in both hosts and fixed what the checks found.

## Technical design

- Save the preferred width and compute the drawn width from the space available, so a small window does not overwrite it.
- Each pane of the split view measures itself.
- Expose the edge as a `separator` with its value, minimum and maximum. Do not animate while dragging.
- Group the secondary bottom actions in a menu below a measured width, not below a window breakpoint.

## Implementation steps

- [x] Land the panel store, the resizer and the layout hook with unit tests of the limits
- [x] Rework the sidebar bottom row for narrow and wide states
- [x] Check macOS title bar controls and the Tauri overlay titlebar at the minimum width
- [x] Capture both hosts at the four widths, in light and dark themes

## Limits

Not part of the Wingdrop exit condition. It runs beside it because the owner asked for it together.

## Evidence (2026-12-24)

Two defects came out of the checks, both fixed here:

- In the split view with both panels open, each folder view fell to 290 px at 1024 px and 178 px at 800 px, below
  the minimum of 360. Each panel now leaves room for both views. A window too narrow for two views and a panel
  hides the panel and shows it again, with its saved width, when there is room.
- On macOS the bar of the second view reserved 90 px for window buttons that only the first view has. The space
  was also missing from the overflow calculation, so the last button went past the edge at 1024 px. Only the bar
  at the left edge of a native window reserves it now, and the calculation subtracts it.

Tauri app on Linux (debug build, Xvfb, driven through tauri-driver), 1920, 1280, 1024 and 800 px:

- One view is 578 px or wider and two views are 388 px or wider each. No control overlaps, leaves the window or
  loses its text.
- Drag, double-click to reset (220 and 280 px) and the arrow keys (16 px a step) work on both edges. Widths of
  236 and 296 px came back after a restart.

Browser against an isolated `wing-server`, in English and Portuguese:

- The same widths, edges and a reload. At the minimum sidebar width of 184 px the menu "More actions" holds
  Settings, Trash and Customize. It opens by pointer and by keyboard, and its entries have the role `menuitem`
  and a name.
- Dragging each edge for 5 seconds over a folder of 5,000 files: median 16.7 ms and 95th percentile 16.8 ms a
  frame, against 16.4 to 16.7 ms idle. The slowest frame took 33.4 ms.
- Captures of both hosts at the four widths, one and two views, light and dark.

macOS title bar: checked in the browser with the page told it runs on macOS, and in the code of the native
window. The sidebar starts 51 px below the top in the desktop app, under the window buttons, and its minimum
width is wider than the space they take. Not run in a macOS window.

Unit tests cover the limits, the fit for one and two views, hiding and showing in a small window, the space for
the window buttons and the overflow calculation.
