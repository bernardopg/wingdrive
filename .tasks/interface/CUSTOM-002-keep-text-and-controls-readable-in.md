---
id: CUSTOM-002
title: Keep text and controls readable in every theme
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S08
tags: [themes, accessibility]
last_updated: 2026-12-24
---

## Description

Secondary text in several themes was below the WCAG AA ratio of 4.5, and nothing measured it. A test now reads every theme file and fails under the limit.

## Implementation Steps

- [x] List the pairs of text and background that the interface draws.
- [x] Measure all built-in themes and fix the colors below the limit with the smallest change in lightness.
- [x] Run the test in CI.
- [x] Look at the main screens in both brand themes.

## Acceptance Criteria

- [x] Text on the app, boxes, menus, sidebar and selected rows reaches 4.5 in every built-in theme
- [x] Text on the accent color reaches 4.5 in every built-in theme
- [x] Status colors used as text reach 4.5 and symbols reach 3
- [x] The test names the theme, the pair and the measured ratio when it fails

## Evidence

- `packages/interface/src/theme/theme.test.ts` measures each pair of `contrast.ts` in every built-in theme and names the theme, the pair and the ratio when one fails. It runs in the frontend job of CI.
- Overview, Explorer, Settings and Quick Preview were looked at in WingDrive Dark and WingDrive Light.
