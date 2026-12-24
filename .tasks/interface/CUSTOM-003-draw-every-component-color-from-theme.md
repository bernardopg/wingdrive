---
id: CUSTOM-003
title: Draw every component color from theme tokens
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S08
tags: [themes, refactor]
last_updated: 2026-12-24
---

## Description

About 530 classes in 101 files used fixed Tailwind colors such as `text-red-400` or `text-white` on an accent button. They ignored the theme and were unreadable in light themes.

## Implementation Steps

- [x] Add tokens for text on the accent, links and symbols.
- [x] Replace fixed colors in the interface and in the primitives. Keep white on black only over photos and video.
- [x] Add a check that refuses new fixed colors outside a short list of files.

## Acceptance Criteria

- [x] Status, accent and symbol colors change with the theme in every screen
- [x] CI fails when a component adds a fixed color
- [x] The media viewers keep their dark background in light themes

## Evidence

- `packages/interface/src/theme/fixedColors.test.ts` refuses a fixed color outside its short list. The phone app has the same check.
- Quick Preview keeps its dark background in WingDrive Light, checked in the running app.
