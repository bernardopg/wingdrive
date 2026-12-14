---
id: DESK-103
title: Keep Explorer search usable in compact windows
status: In Progress
assignee: bernardopg
parent: DESK-000
priority: High
milestone: M3
tags: []
last_updated: 2026-12-13
---

## Description

Filters covered results at the supported minimum window size.

## Implementation Steps

Adapt panel visibility to window size and constrain the toolbar to its available space.

## Acceptance Criteria

- [x] Verify 768 by 500 and 1024 by 700 with Portuguese labels
- [x] Keep search controls and results accessible when toggling panels

## Evidence

[Linux audit and regression checks](../../docs/ci/desktop-audit.md). Awaiting merge.
