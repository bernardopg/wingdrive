---
id: NAV-000
title: Multi-Window System
status: In Progress
assignee: bernardopg
parent: UI-000
priority: Medium
tags: [navigation, windows, architecture, upstream-backlog]
whitepaper: N/A
last_updated: 2026-12-13
milestone: M5
sprint: S10
---

## Description

Current state: Settings, Inspector, Quick Preview, Job Manager, Wingbot, Wingdrop, context-menu, drag-overlay, floating-controls, and voice-overlay window routes exist and share library state. Independent Explorer windows, persistent geometry, and cross-window file drag/drop remain.

Implement support for multiple windows, each with independent navigation state. Users can open multiple Explorer windows, media viewers, or settings panels.

## Implementation Notes

- Each window has independent router state
- Tauri: use multi-window API
- Web: use browser windows or tabs
- Window state persists (size, position, route)
- Cross-window communication via events

## Acceptance Criteria

- [x] Open new Explorer window from menu (DESK-015, #217; runtime check in S04)
- [x] Each window has independent navigation
- [ ] Window position/size persists
- [ ] Cross-window drag and drop
- [x] Windows share library state
- [ ] Close all windows command
- [ ] Platform-specific window controls (traffic lights on macOS)

## Linux audit (2026-12-13)

Ctrl+N opened a second Explorer. Opening a subfolder there left the first window at the root.
