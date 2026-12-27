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
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 on Windows 11 with 3.19.0, where scrollbars take 10 pixels. The Media view scrolls sideways by those 10 pixels (content 773, view 763), and the scrollbars are white in WingDrive Dark because the page keeps `color-scheme: normal`. The rows do not overlap at any of the six widths of DESK-109.

## Implementation Steps

- [ ] Subtract the vertical scrollbar from the width of the rows
- [ ] Set `color-scheme` from the theme

## Acceptance Criteria

- [ ] The Media view has no horizontal scrollbar on Windows
- [ ] Scrollbars follow the light and dark themes
