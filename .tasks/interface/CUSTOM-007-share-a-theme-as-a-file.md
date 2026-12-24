---
id: CUSTOM-007
title: Share a theme as a file
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: Medium
milestone: M11
sprint: S08
tags: [themes, sharing]
last_updated: 2026-12-24
---

## Description

A theme is worth sharing. The editor writes and reads a small JSON file.

## Implementation Steps

- [x] Define a versioned file format.
- [x] Export and import from the theme list.
- [x] Validate the file before showing it, and keep both themes when the name exists.

## Acceptance Criteria

- [x] An exported theme gives the same colors when imported on another computer
- [x] A broken, oversized or newer file is refused with a clear message
- [x] The format is described in the documentation

## Evidence

- `theme.test.ts` covers the round trip of a file and the refusals by size, format, version, name and color.
- `docs/react/ui/colors.mdx` describes the format.
