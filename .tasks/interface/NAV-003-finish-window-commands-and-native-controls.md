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

- [ ] Switch focus rapidly between two windows and verify that shortcuts do not close another window or stop a running job.

## Engineering notes and existing criteria

## Description

Make multi-window shutdown and platform controls consistent.

## Acceptance Criteria

- [x] Add Close All Windows with keyboard access
- [ ] Check macOS traffic lights and Linux and Windows controls

## Verification on 2026-12-21

Ctrl+Shift+W removed both Explorer views in an isolated GTK session. File and clipboard menu events target the focused webview. The daemon stays alive. A sustained job during rapid focus changes and macOS controls still need native verification.
