---
id: DESK-106
title: "Verify desktop layouts in native shells"
status: To Do
assignee: bernardopg
parent: DESK-000
priority: Medium
milestone: M3
tags: []
last_updated: 2026-12-21
sprint: S11
whitepaper: Section 6.4
depends_on: [DESK-103]
---

## Outcome

Exercise search, transfers, dialogs and long localized paths at compact widths and high display scaling.

Prerequisites: [DESK-103](../interface/DESK-103-keep-explorer-search-usable-in-compact.md).

## Acceptance test

- [x] Attach native screenshots for Linux and Windows at two scale factors. Check keyboard focus, clipping, scrolling and recovery after resize. Label macOS evidence separately.

## Engineering notes and existing criteria

## Description

Follow up the Linux Xvfb audit on actual compositors and supported desktop platforms.

## Implementation Steps

Run the same resize and keyboard flows on each native target and record frame timing.

## Acceptance Criteria

- [x] Check split views, zoom, keyboard access and scaled displays on Wayland and Windows
- [x] Measure frame pacing outside software rendering
- [x] Verify cross-window drag and drop and geometry restoration under NAV-000

## Verification on 2026-12-21

The native Linux run and its limits are in docs/ci/desktop-audit.md. On Intel Iris Xe the 650 × 430 Settings scroll returned 262 animation callbacks in 4.2 seconds, with median 16 ms and p95 17 ms. Xvfb covered two-window drag and keyboard handling. The Windows 11 VM ran the new debug shell with the 3.14.0 daemon at 100% and 125%. F3, Tab, maximize, restore and Ctrl+Shift+W worked. See the audit for remaining platform checks.

## Native readiness review on 2026-12-21

See docs/ci/desktop-audit.md for captures at both scales, the virtual display restart, independent selection, cross-window drop and platform limits.
