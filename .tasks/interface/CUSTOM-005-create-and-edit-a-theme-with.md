---
id: CUSTOM-005
title: Create and edit a theme with a live preview of each element
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S08
tags: [themes, settings, editor]
last_updated: 2026-12-24
---

## Description

Settings, Appearance only picked from a list. A person can now start from any theme and change its colors while each element shows the result.

## Implementation Steps

- [x] Open the editor from a new theme, from a copy of a built-in theme or from a custom theme.
- [x] Group colors by text, backgrounds, sidebar, menus, accent, icons and status.
- [x] Preview the sidebar, the file list, buttons, fields, menus, dialogs, status and icons, and mark what the color in focus changes.
- [x] Offer a short set of main colors that derives the others, and the full list.
- [x] Show the contrast of each pair and offer to fix it.
- [x] Add undo, reset for each color, save, duplicate, rename and delete.

## Acceptance Criteria

- [x] Every token in the editor has at least one element in the preview
- [x] The preview changes while a color is edited, and the app changes only after saving or while trying the theme
- [x] Cancel leaves the theme as it was
- [x] The editor works by keyboard and in English and Portuguese
- [x] Low contrast is reported with its ratio, and one action fixes it

## Evidence

- Tests: `Settings/theme/*.test.tsx` and `theme.test.ts`, with a check that every token has an element in the preview.
- Runtime check: while the accent changed to `#e11d48` in the editor the app and a second window kept `#7c3aed`; Cancel left no theme behind; Save changed both windows.
