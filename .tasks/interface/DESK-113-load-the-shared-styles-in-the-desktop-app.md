---
id: DESK-113
title: "Load the shared styles in the desktop app"
status: To Do
assignee: bernardopg
priority: Medium
milestone: M3
sprint: S11
tags: [desktop, theme, bug]
related_tasks: [DESK-112]
last_updated: 2026-12-28
---

## Description

`packages/interface/package.json` says `"sideEffects": false`, so the bundler of the desktop app drops `import "./styles.css"` from `packages/interface/src/index.tsx`. The web client imports the file itself in `apps/web/src/main.tsx`. Found during #849 by searching both bundles.

The desktop app therefore misses the rules of `packages/interface/src/styles.css`: the overscroll rule, the transparent window of the voice overlay, the checkerboard, the audio gradient and the colors of checkboxes and radio buttons. It also shows the scrollbars that the web client hides.

## Implementation Steps

- [ ] Load the file in every window of the desktop app
- [ ] Decide for the scrollbars: the same in both clients, or a rule that says where they differ
- [ ] Write a test that fails when the desktop bundle lacks a rule of the file

## Acceptance Criteria

- [ ] The desktop bundle contains every rule of the file
- [ ] Checkboxes and radio buttons have the theme colors in the desktop app, in a dark and a light theme
- [ ] The voice overlay has a transparent window
- [ ] The web client looks as before
