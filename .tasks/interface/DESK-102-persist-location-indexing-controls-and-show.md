---
id: DESK-102
title: Persist location indexing controls and show real activity
status: In Progress
assignee: bernardopg
parent: DESK-000
priority: High
milestone: M3
tags: []
last_updated: 2026-12-13
---

## Description

Remove sample devices, sample history and temporary rules from the location inspector.

## Implementation Steps

Bind the inspector to location data and job policies. Refresh the active watcher after changes.

## Acceptance Criteria

- [x] Save indexing depth and supported exclusion rules per location
- [x] Show actual timestamps and host without implying access
- [x] Translate scan phases and avoid fabricated progress

## Evidence

[Linux audit and regression checks](../../docs/ci/desktop-audit.md). Awaiting merge.
