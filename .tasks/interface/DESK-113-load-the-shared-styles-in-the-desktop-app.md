---
id: DESK-113
title: "Load the shared styles in the desktop app"
status: Done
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

- [x] Load the file in every window of the desktop app
- [x] Decide for the scrollbars: the same in both clients, or a rule that says where they differ
- [x] Write a test that fails when the desktop bundle lacks a rule of the file

## Acceptance Criteria

- [x] The desktop bundle contains every rule of the file
- [x] Checkboxes and radio buttons have the theme colors in the desktop app, in a dark and a light theme
- [x] The voice overlay has a transparent window
- [x] The web client looks as before

## Evidence (2026-12-28)

Merged in #852 at `24ef5192c`. The desktop bundle ran in Chromium with scrollbars that take room, against a real daemon.

| Check | Before | After |
|---|---|---|
| Rules of `styles.css` in the desktop bundle | none | all, compared by `apps/tauri/src/styles.test.js` |
| Computed style in ten windows of the app | missing in all | in effect in all |
| Checkboxes and radio buttons in WingDrive Dark, WingDrive Light and Nord | blue, empty ones white in dark themes | colors of the theme |
| Alpha at the top corners of the voice overlay | 255 | 0 |
| Six pages of the web client in two themes | | same, except one radio rule |

Decision: the desktop app shows scrollbars and the web client hides them. The rule is in `docs/react/ui/platform.mdx`.

Limits: no Tauri window ran. WebKitGTK, WebView2 and macOS were not tested. The other transparent windows are in [DESK-115](DESK-115-repair-the-small-windows-of-the-desktop-app.md).
