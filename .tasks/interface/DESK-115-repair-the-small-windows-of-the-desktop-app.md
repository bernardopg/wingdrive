---
id: DESK-115
title: "Repair the small windows of the desktop app"
status: To Do
assignee: bernardopg
priority: Medium
milestone: M3
sprint: S11
tags: [desktop, explorer, bug]
related_tasks: [DESK-113, DESK-114, CORE-037]
last_updated: 2026-12-28
---

## Description

Found during #852 and older than it:

- The jobs window crashes. `JobsScreen` calls `useNavigate()`, and the window has no router (`apps/tauri/src/App.tsx`).
- The floating controls crash, because they use `usePlatform()` without a `PlatformProvider`. Only the demo window opens them.
- The windows of the drag overlay and the context menu are transparent, but `body` paints them in the color of the app (`apps/tauri/src/index.css`). Only the voice overlay has the `overlay-window` class.
- A live update goes to the first list of an answer. The keys arrive in alphabetical order, so a folder search puts files into `available_filters` and its results never change (`packages/ts-client/src/hooks/useNormalizedQuery.ts`).
- A folder that was opened before it was indexed sends each new file with two IDs. A new file can show twice for up to 5 s.
- The drag demo window cannot scroll since #852 (`apps/tauri/src/components/DragDemo.tsx`).

## Implementation Steps

- [ ] Give each window the providers it uses, or remove a window that nothing opens
- [ ] Make the transparent windows transparent with one rule
- [ ] Name the list that a live update belongs to, and refuse to guess
- [ ] Give a file one identity before and after its folder is indexed

## Acceptance Criteria

- [ ] A test opens each window of the app, and none shows the error screen
- [ ] The corners of the drag overlay and of the context menu have alpha 0
- [ ] A new file that matches an open folder search changes its results, and the filters stay as they were
- [ ] 300 new files in a folder that is indexed while it is open never show a double
