---
id: NAV-003
title: "Route native commands to the active window"
status: To Do
assignee: bernardopg
parent: NAV-000
priority: Medium
milestone: M3
tags: []
last_updated: 2026-12-21
sprint: S11
whitepaper: Section 6.4
---

## Outcome

Map close, focus, minimize and new-window commands to an explicit target.

## Acceptance test

- [x] Switch focus rapidly between two windows and verify that shortcuts do not close another window or stop a running job.

## Engineering notes and existing criteria

## Description

Make multi-window shutdown and platform controls consistent.

## Acceptance Criteria

- [x] Add Close All Windows with keyboard access
- [ ] Check macOS traffic lights and Linux and Windows controls

## Verification on 2026-12-21

Ctrl+Shift+W removed both Explorer views in an isolated GTK session. File and clipboard menu events target the focused webview. The daemon stays alive. A sustained job during rapid focus changes and macOS controls still need native verification.

## Native readiness review on 2026-12-21

The native close command checks the calling Explorer and its focus together. After 28 focus changes, Ctrl+W closed only the second Explorer while the copy was at 47%. The copy completed. The macOS VM reached the login screen only.
