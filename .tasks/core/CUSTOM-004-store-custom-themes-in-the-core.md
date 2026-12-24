---
id: CUSTOM-004
title: Store custom themes in the core with validation
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S08
tags: [themes, config]
last_updated: 2026-12-24
---

## Description

A custom theme has to reach every window and survive a restart, so the core stores it next to the other preferences.

## Implementation Steps

- [x] Add a custom theme type with an id, a name, a built-in base and its changed colors.
- [x] Add actions to save and delete a theme.
- [x] Refuse unknown colors, invalid values, long names and too many themes.
- [x] Tell every open window when a theme changes.
- [x] Generate the TypeScript types.

## Acceptance Criteria

- [x] A saved theme survives a restart and appears in every window
- [x] Deleting the active theme returns to its base
- [x] Invalid input is refused with the name of the field
- [x] A configuration file with a broken theme still loads

## Evidence

- `core/tests/app_config_action_test.rs` (9 tests) covers save, delete, refused input with the name of the field and a configuration file with a broken theme.
- Runtime check: a saved theme changed a second open window, was still active after a restart of the server, and deleting it returned both windows to its base.
