---
id: DESK-106
title: "Verify desktop layouts in native shells"
status: To Do
assignee: bernardopg
parent: DESK-000
priority: Medium
milestone: M3
tags: []
last_updated: 2026-12-14
sprint: S11
whitepaper: Section 6.4
depends_on: [DESK-103]
---

## Outcome

Exercise search, transfers, dialogs and long localized paths at compact widths and high display scaling.

Prerequisites: [DESK-103](../interface/DESK-103-keep-explorer-search-usable-in-compact.md).

## Acceptance test

- [ ] Attach native screenshots for Linux and Windows at two scale factors. Check keyboard focus, clipping, scrolling and recovery after resize. Label macOS evidence separately.

## Engineering notes and existing criteria

## Description

Follow up the Linux Xvfb audit on actual compositors and supported desktop platforms.

## Implementation Steps

Run the same resize and keyboard flows on each native target and record frame timing.

## Acceptance Criteria

- [ ] Check split views, zoom, keyboard access and scaled displays on Wayland and Windows
- [ ] Measure frame pacing outside software rendering
- [ ] Verify cross-window drag and drop and geometry restoration under NAV-000
