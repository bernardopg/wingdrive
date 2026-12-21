---
id: NAV-000
title: "Keep independent windows consistent"
status: To Do
assignee: bernardopg
parent: UI-000
priority: Medium
tags: [navigation, windows, architecture, partial]
whitepaper: Section 6.4
last_updated: 2026-12-21
milestone: M3
sprint: S11
---

## Outcome

Define which state follows the window and which follows the active library.

Resume from the evidence below. This work was partially complete in S10 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Navigate in two windows, rename a shared file and close one. The other retains its own path, selection and active jobs.

## Engineering notes and existing criteria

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
- [x] Window position/size persists
- [x] Cross-window drag and drop
- [x] Windows share library state
- [x] Close all windows command
- [x] Platform-specific window controls (traffic lights on macOS)

## Linux audit (2026-12-13)

Ctrl+N opened a second Explorer. Opening a subfolder there left the first window at the root.

## Native readiness review on 2026-12-21

Two native Explorers showed the same rename. The surviving window kept Source and its independent selection after the other closed. The 16,000-file copy completed with zero differences. See docs/ci/desktop-audit.md for the drop, geometry and focus evidence. The native macOS controls passed on 3.16.1. See the separate Dock reopen regression in the audit.
